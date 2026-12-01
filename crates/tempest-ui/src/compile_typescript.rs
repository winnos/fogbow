//! Run the project's compiler and publish its completed diagnostics to Problems.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext, Context, Div, Stateful, Window, prelude::*};
use tempest_format::{TscError, parse_tsc_output, typescript_compiler};
use tempest_process::ExitStatus;
use tempest_run::Target;

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        dock::ToolWindowId,
        problems_window::Tab,
        project_problems::{ProjectProblems, Source, Status},
        runs::{Identity, RunId, State},
        tsconfig::{self, Pick},
        typescript::expand_tsdk,
    },
};

enum Compile {
    Choose(Vec<PathBuf>),
    Ready(PathBuf, Target),
}

fn prepare_compile(
    root: PathBuf,
    config: Option<PathBuf>,
    active: Option<PathBuf>,
    tsdk: Option<PathBuf>,
) -> Result<Compile, TscError> {
    let config = match config {
        Some(config) => root
            .join(config)
            .canonicalize()
            .ok()
            .and_then(|path| path.strip_prefix(&root).ok().map(Path::to_owned))
            .filter(|path| tsconfig::is_tsconfig(path))
            .ok_or(TscError::MissingConfig)?,
        None => match tsconfig::pick(&tsconfig::candidates(&root), active.as_deref()) {
            Pick::One(config) => config,
            Pick::Choose(configs) => return Ok(Compile::Choose(configs)),
            Pick::None => return Err(TscError::MissingConfig),
        },
    };
    let compiler = typescript_compiler(&root, &config, tsdk.as_deref())?;
    let compiler = compiler.strip_prefix(&root).unwrap_or(&compiler);
    let path_error = || {
        TscError::Failed("The TypeScript compiler paths could not be used in a Run command".into())
    };
    let line = shlex::try_join([
        "node",
        compiler.to_str().ok_or_else(path_error)?,
        "-p",
        config.to_str().ok_or_else(path_error)?,
        "--noEmit",
        "--pretty",
        "false",
    ])
    .map_err(|_| path_error())?;
    Ok(Compile::Ready(config, Target::Command { line, cwd: root }))
}

impl Foundation {
    fn compile_available(&self) -> bool {
        self.can_start_run()
            && self.canonical_file_operation_root.is_some()
            && !self.code_quality.is_shutting_down()
    }

    pub(crate) fn compile_action_context(&self, context: &mut ActionContext) {
        context.compile_typescript = self.compile_available();
    }

    pub(crate) fn compile_typescript(
        &mut self,
        config: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.compile_available() {
            return;
        }
        let root = self.canonical_file_operation_root.clone().unwrap();
        let active = self.documents.active().and_then(|doc| {
            if doc.is_diff() {
                return None;
            }
            doc.key()?
                .path()
                .strip_prefix(&root)
                .ok()
                .map(Path::to_owned)
        });
        let tsdk = expand_tsdk(&self.settings.typescript_tsdk);
        let expected = root.clone();
        self.clear_menu(cx);
        let task = cx.background_spawn(async move { prepare_compile(root, config, active, tsdk) });
        self.runs.hooks.compile_request = Some(cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.compile_available()
                    || this.canonical_file_operation_root.as_ref() != Some(&expected)
                {
                    return;
                }
                match result {
                    Ok(Compile::Choose(configs)) => {
                        this.open_tsconfig_chooser(configs, window, cx);
                    }
                    Ok(Compile::Ready(config, target)) => {
                        this.problems_window.model.tab = Tab::Project;
                        this.runs.hooks.compile_window = Some(window.window_handle());
                        let label = format!("Compile: {}", config.display());
                        let identity = Identity::from(&target);
                        if let Some(run) = this
                            .runs
                            .model
                            .entries()
                            .iter()
                            .find(|run| run.identity == identity)
                        {
                            this.runs.hooks.compiles.insert(run.id, config);
                        } else {
                            this.runs.hooks.starting_compile = Some(config);
                        }
                        this.start_run(identity, &label, target, window, cx);
                        this.sync_project_errors(cx);
                    }
                    Err(error) => {
                        this.problems_window.model.tab = Tab::Project;
                        this.sync_project_errors(cx);
                        this.runs.hooks.active_compile = None;
                        let message = match error {
                            TscError::MissingConfig => {
                                "No TypeScript configuration was found in this project".into()
                            }
                            error => error.to_string(),
                        };
                        let project = &mut this.code_quality.project;
                        let problems = &mut project.problems;
                        if matches!(problems.source, Source::Compile(_)) {
                            project.raw_problems.clear();
                            problems.clear();
                            problems.source = Source::Check;
                        }
                        problems.status = Status::Unavailable(message);
                        this.show_tool_window(ToolWindowId::Problems, window, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn finish_compile(&mut self, id: RunId, state: &State, cx: &mut Context<Self>) {
        let Some(config) = self.runs.hooks.compiles.get(&id).cloned() else {
            return;
        };
        let Some(capture) = self.runs.hooks.captures.get(&id).cloned() else {
            return;
        };
        let bytes = std::mem::take(&mut *capture.lock().unwrap());
        if self.runs.hooks.active_compile != Some(id) {
            return;
        }
        // A short-lived attempt may have exited before the next render.
        self.sync_project_errors(cx);
        let Some(root) = self
            .canonical_file_operation_root
            .clone()
            .filter(|_| self.compile_available())
        else {
            self.runs.hooks.active_compile = None;
            return;
        };
        let status = match state {
            State::Exited(status) => *status,
            State::Failed(message) => {
                self.runs.hooks.active_compile = None;
                let project = &mut self.code_quality.project;
                project.raw_problems.clear();
                let problems = &mut project.problems;
                problems.clear();
                problems.source = Source::Compile(config);
                problems.status = Status::Failed(message.clone());
                return;
            }
            _ => {
                self.runs.hooks.active_compile = None;
                return;
            }
        };
        let Some(window) = self.runs.hooks.compile_window else {
            return;
        };
        let parse_root = root.clone();
        let parse = cx.background_spawn(async move {
            ProjectProblems::group(parse_tsc_output(
                &parse_root,
                &String::from_utf8_lossy(&bytes),
            ))
        });
        cx.spawn(async move |this, cx| {
            let rows = parse.await;
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    if this.runs.hooks.active_compile != Some(id)
                        || !this
                            .runs
                            .hooks
                            .captures
                            .get(&id)
                            .is_some_and(|current| Arc::ptr_eq(current, &capture))
                    {
                        return;
                    }
                    this.runs.hooks.active_compile = None;
                    if !this.compile_available()
                        || this.canonical_file_operation_root.as_ref() != Some(&root)
                    {
                        return;
                    }
                    let project = &mut this.code_quality.project;
                    let problems = &mut project.problems;
                    problems.status = match status {
                        ExitStatus::Code(0) => Status::Done,
                        _ if !rows.is_empty() => Status::Done,
                        ExitStatus::Code(code) => {
                            Status::Failed(format!("TypeScript compiler exited with code {code}"))
                        }
                        ExitStatus::Signal(signal) => {
                            Status::Failed(format!("TypeScript compiler exited by signal {signal}"))
                        }
                    };
                    problems.source = Source::Compile(config);
                    let has_errors = !rows.is_empty();
                    project.raw_problems = rows;
                    problems.replace_grouped(
                        this.analysis
                            .visible_project_problems(&project.raw_problems, Some(&root)),
                    );
                    this.problems_window.model.tab = Tab::Project;
                    if has_errors {
                        this.show_tool_window(ToolWindowId::Problems, window, cx);
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }
}

pub(crate) fn register_compile_action(
    node: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    node.when(
        ActionId::CompileTypeScript.spec().enabled(context, true),
        |node| {
            node.on_action(
                cx.listener(|this, _: &actions::CompileTypeScript, window, cx| {
                    let config = this
                        .menu_target
                        .as_ref()
                        .filter(|target| !target.folder && tsconfig::is_tsconfig(&target.path));
                    this.compile_typescript(config.map(|target| target.path.clone()), window, cx);
                }),
            )
        },
    )
}
