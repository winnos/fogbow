//! Route editor and Project tree files through the existing Run configuration and process host.
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::Ordering},
    thread,
};

use futures::channel::oneshot;
use gpui::{AppContext, Context, Div, Stateful, Window, prelude::*};
use tempest_format::{Tool, discover};
use tempest_run::{
    Target,
    typescript::{Choice, NodeVersion, NodeVersions, Probe, Stripping, choose, is_runnable},
};

use crate::{
    actions,
    foundation::Foundation,
    run_hooks::Note,
    state::{
        actions::{ActionContext, ActionId},
        dialog::Dialog,
        label::single_line,
        run_configs::Configs,
    },
};

#[derive(Default)]
pub(crate) struct State {
    versions: Arc<Mutex<NodeVersions>>,
    files: HashMap<PathBuf, FileConfig>,
}

struct FileConfig {
    name: String,
    cwd: PathBuf,
    note: Option<Note>,
}

impl State {
    pub(crate) fn note(&self, name: &str, cwd: &Path) -> Option<&Note> {
        self.files
            .values()
            .find(|entry| entry.name == name && entry.cwd == cwd)
            .and_then(|entry| entry.note.as_ref())
    }

    fn select_file(&mut self, configs: &mut Configs, file: &RunFile) -> bool {
        if let Some(entry) = self.files.get(&file.path)
            && configs.select_matching(|config| {
                config.name == entry.name
                    && matches!(&config.target, Target::Command { line, cwd }
                        if cwd == &entry.cwd
                            && command_entry_point(line)
                                .is_none_or(|target| cwd.join(target) == file.path))
            })
        {
            return true;
        }
        let found = configs.select_matching(|config| {
            let Target::Command { line, cwd } = &config.target else {
                return false;
            };
            command_entry_point(line).is_some_and(|target| cwd.join(target) == file.path)
        });
        // A command the parser cannot read still belongs to the file it was created for, unless
        // another remembered file claims that name and directory.
        let found = found
            || !self.files.iter().any(|(path, entry)| {
                *path != file.path && entry.name == file.name && entry.cwd == file.cwd
            }) && configs.select_matching(|config| {
                config.name == file.name
                    && matches!(&config.target, Target::Command { line, cwd }
                        if *cwd == file.cwd && command_entry_point(line).is_none())
            });
        if found {
            self.remember(configs, file.path.clone(), None);
        }
        found
    }

    fn remember(&mut self, configs: &Configs, path: PathBuf, note: Option<Note>) {
        self.files.retain(|_, entry| {
            configs.saved.iter().chain(&configs.temporary).any(|config| {
                config.name == entry.name
                    && matches!(&config.target, Target::Command { cwd, .. } if cwd == &entry.cwd)
            })
        });
        let entry = configs.selected().unwrap();
        let Target::Command { cwd, .. } = &entry.target else {
            return;
        };
        self.files
            .retain(|_, file| file.name != entry.name || file.cwd != *cwd);
        self.files.insert(
            path,
            FileConfig {
                name: entry.name.clone(),
                cwd: cwd.clone(),
                note,
            },
        );
    }
}

fn command_entry_point(line: &str) -> Option<PathBuf> {
    let words = shlex::split(line)?;
    let program = Path::new(words.first()?).file_name()?.to_str()?;
    let args = &words[1..];
    let script = match (program, args) {
        ("node", [flag, loader, script, ..]) if flag == "--loader" && loader == "ts-node/esm" => {
            script
        }
        ("node", [flag, script, ..]) if flag == "--experimental-strip-types" => script,
        ("node" | "tsx" | "ts-node", [script, ..]) if !script.starts_with('-') => script,
        _ => return None,
    };
    let script = Path::new(script);
    is_runnable(script).then(|| script.to_owned())
}

struct RunFile {
    path: PathBuf,
    name: String,
    cwd: PathBuf,
}

impl RunFile {
    fn resolve(path: &Path, root: &Path) -> Option<Self> {
        let name = single_line(path.file_name()?.to_str()?);
        let path = path.canonicalize().ok()?;
        if !path.starts_with(root) || !path.is_file() {
            return None;
        }
        let cwd = path
            .ancestors()
            .skip(1)
            .take_while(|dir| dir.starts_with(root))
            .find(|dir| dir.join("package.json").is_file())
            .unwrap_or(root)
            .to_owned();
        Some(Self { path, name, cwd })
    }

    fn choose(
        &self,
        root: &Path,
        path: &OsStr,
        node: Option<NodeVersion>,
    ) -> Result<Choice, String> {
        let discover_bin = |tool| {
            discover(tool, root, &self.path, true, Some(path))
                .ok()
                .and_then(|tool| relative_bin(&self.cwd, &tool.bin))
        };
        let (tsx, ts_node) = if node.is_none_or(|node| node.stripping() == Stripping::Unsupported) {
            let tsx = discover_bin(Tool::Tsx);
            let ts_node = tsx.is_none().then(|| discover_bin(Tool::TsNode)).flatten();
            (tsx, ts_node)
        } else {
            (None, None)
        };
        let esm_package = ts_node.is_some()
            && fs::read(self.cwd.join("package.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .is_some_and(|manifest| {
                    manifest.get("type").and_then(|kind| kind.as_str()) == Some("module")
                });
        choose(&Probe {
            file: self.path.strip_prefix(&self.cwd).unwrap(),
            node,
            tsx: tsx.as_deref(),
            ts_node: ts_node.as_deref(),
            esm_package,
        })
    }
}

fn relative_bin(cwd: &Path, bin: &Path) -> Option<PathBuf> {
    let ancestor = cwd.ancestors().find(|dir| bin.starts_with(dir))?;
    let mut relative = PathBuf::new();
    for _ in cwd.strip_prefix(ancestor).ok()?.components() {
        relative.push("..");
    }
    relative.push(bin.strip_prefix(ancestor).ok()?);
    Some(relative)
}

impl Foundation {
    pub(crate) fn run_file_available(&self) -> bool {
        self.can_start_run()
            && !self.code_quality.is_shutting_down()
            && self.canonical_file_operation_root.is_some()
            && self.run_config_load.is_none()
    }

    fn run_file_target(&self) -> Option<&Path> {
        let path = if let Some(target) = &self.menu_target {
            (!target.folder).then_some(target.path.as_path())?
        } else {
            let document = self.documents.active()?;
            if document.is_diff() {
                return None;
            }
            document.key()?.path()
        };
        is_runnable(path).then_some(path)
    }

    pub(crate) fn run_file_action_context(&self, context: &mut ActionContext) {
        context.run_file_available = self.run_file_available();
        context.run_file = self.run_file_target().is_some();
        self.compile_action_context(context);
    }

    pub(crate) fn run_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !ActionId::RunFile
            .spec()
            .enabled(&self.action_context(), true)
        {
            return;
        }
        let path = self.run_file_target().unwrap().to_owned();
        let root = self.canonical_file_operation_root.clone().unwrap();
        self.clear_menu(cx);
        let scope = root.clone();
        let resolve = cx.background_spawn(async move { RunFile::resolve(&path, &scope) });
        cx.spawn_in(window, async move |this, cx| {
            let file = resolve.await;
            let output = this
                .update_in(cx, |this, window, cx| {
                    if !this.run_file_current(&root) {
                        return None;
                    }
                    let Some(file) = file else {
                        this.run_file_notice(
                            "The file is missing or outside the project.".into(),
                            cx,
                        );
                        return None;
                    };
                    if this
                        .runs
                        .typescript
                        .select_file(&mut this.run_configs, &file)
                    {
                        this.recheck_run_selection();
                        this.run_selected(window, cx);
                        cx.notify();
                        return None;
                    }
                    let path = crate::run_environment::path(
                        this.run_environment.as_ref(),
                        &mut this.runs.path_probe,
                        cx,
                    );
                    let versions = this.runs.typescript.versions.clone();
                    let (cancelled, finished) = this.code_quality.register();
                    let (send, receive) = oneshot::channel();
                    let root = root.clone();
                    thread::spawn(move || {
                        let resolution = futures::executor::block_on(path);
                        let node =
                            versions
                                .lock()
                                .unwrap()
                                .probe(&resolution.path, &file.cwd, &cancelled);
                        let result = (!cancelled.load(Ordering::Acquire))
                            .then(|| file.choose(&root, &resolution.path, node));
                        let _ = finished.send(());
                        let _ = send.send((file, result));
                    });
                    Some(receive)
                })
                .ok()
                .flatten();
            if let Some(output) = output
                && let Ok((file, Some(result))) = output.await
            {
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.run_file_current(&root) {
                        this.finish_run_file(file, result, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn run_file_current(&self, root: &Path) -> bool {
        self.run_file_available() && self.canonical_file_operation_root.as_deref() == Some(root)
    }

    fn finish_run_file(
        &mut self,
        file: RunFile,
        result: Result<Choice, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .runs
            .typescript
            .select_file(&mut self.run_configs, &file)
        {
            let choice = match result {
                Ok(choice) => choice,
                Err(message) => return self.run_file_notice(message, cx),
            };
            let target = Target::Command {
                line: choice.line.clone(),
                cwd: file.cwd.clone(),
            };
            self.run_configs.record_temporary(&file.name, target);
            self.runs.typescript.remember(
                &self.run_configs,
                file.path,
                Some(Note {
                    line: choice.line,
                    text: choice.note,
                }),
            );
        }
        self.recheck_run_selection();
        self.run_selected(window, cx);
        cx.notify();
    }

    fn run_file_notice(&mut self, message: String, cx: &mut Context<Self>) {
        self.replace_dialog(Some(Dialog::notice(
            "Could not run TypeScript file".into(),
            message,
        )));
        cx.notify();
    }
}

pub(crate) fn register_run_file_actions(
    node: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    node.when(ActionId::RunFile.spec().enabled(context, true), |node| {
        node.on_action(cx.listener(|this, _: &actions::RunFile, window, cx| {
            this.run_file(window, cx);
        }))
    })
    .map(|node| crate::compile_typescript::register_compile_action(node, context, cx))
}
