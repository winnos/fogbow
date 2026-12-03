use std::{fs, io, path::PathBuf};

use gpui::{prelude::*, *};
use tempest_run::{detect, discover_scripts};

use crate::{
    dock_panels::{empty_panel, header_control},
    foundation::Foundation,
    state::{
        dock::ToolWindowId,
        npm_scripts::{Row, Scripts},
        scenes::Step,
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

pub(crate) const TRUST_NOTICE: &str = "Trust this folder to run project tools";

#[derive(Default)]
pub(crate) struct Panel {
    pub model: Scripts,
    pub scene: Option<Step>,
    root: Option<PathBuf>,
    loading: Option<Task<()>>,
    error: Option<&'static str>,
    scroll: ScrollHandle,
}

impl Foundation {
    pub(crate) fn ensure_npm_scripts(&mut self, cx: &mut Context<Self>) {
        if self.dock.showing(ToolWindowId::NpmScripts) && self.npm_scripts.root != self.project_root
        {
            self.refresh_npm_scripts(cx);
        }
    }

    fn refresh_npm_scripts(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project_root.clone() else {
            return;
        };
        if self.npm_scripts.scene.is_some() || self.quit_started || self.project_switch_waiting {
            return;
        }
        if self.npm_scripts.root.as_ref() != Some(&root) {
            self.npm_scripts = Panel::default();
        }
        if self.npm_scripts.loading.is_some() {
            return;
        }
        self.npm_scripts.root = Some(root.clone());
        self.npm_scripts.error = None;
        let job = cx.background_spawn(async move {
            let root = root
                .canonicalize()
                .map_err(|_| "Could not open the project folder")?;
            let packages = discover_scripts(&root);
            let angular = tempest_run::discover_angular_targets(&root, &packages);
            if packages.is_empty() {
                match fs::metadata(root.join("package.json")) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    _ => return Err("Could not read package.json"),
                }
            }
            let packages = packages
                .into_iter()
                .map(|package| {
                    let manager = detect(&package.dir, &root);
                    (package, manager)
                })
                .collect::<Vec<_>>();
            Ok((root, packages, angular))
        });
        self.npm_scripts.loading = Some(cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |view, cx| {
                let panel = &mut view.npm_scripts;
                panel.loading = None;
                match result {
                    Ok((root, packages, angular)) => {
                        panel.model.replace(&root, packages.clone());
                        view.run_config_packages =
                            packages.into_iter().map(|(package, _)| package).collect();
                        view.replace_angular_run_targets(angular, cx);
                        view.recheck_run_selection();
                    }
                    Err(error) => {
                        panel.model = Scripts::default();
                        panel.error = Some(error);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn npm_scripts_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.tool_window_focused(ToolWindowId::NpmScripts)
            || event.keystroke.modifiers != Modifiers::default()
        {
            return false;
        }
        match event.keystroke.key.as_str() {
            "up" | "down" => {
                if let Some(index) = self.npm_scripts.model.step(event.keystroke.key == "down") {
                    self.npm_scripts.scroll.scroll_to_item(index);
                    cx.notify();
                }
            }
            "enter" => {
                if let Some(index) = self.npm_scripts.model.selected {
                    self.run_npm_script(index, window, cx);
                }
            }
            _ => return false,
        }
        true
    }

    fn run_npm_script(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_start_run() || self.npm_scripts.scene.is_some() {
            return;
        }
        let Some(Row::Script { label, target }) = self.npm_scripts.model.rows.get(index) else {
            return;
        };
        let label = label.clone();
        let target = target.clone();
        self.run_script_from_list(&label, target, window, cx);
    }

    pub(crate) fn npm_can_run(&self) -> bool {
        match self.npm_scripts.scene {
            Some(step) => step == Step::NpmScripts,
            None => self.can_start_run(),
        }
    }

    pub(crate) fn npm_scripts_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let c = &a.theme.color;
        let s = &a.scales;
        let panel = &self.npm_scripts;
        let can_run = self.npm_can_run();
        let show_notice = match panel.scene {
            Some(step) => step == Step::NpmScriptsUntrusted,
            None => self.project_root.is_some() && self.server_trust() != Some(true),
        };
        let can_refresh = panel.scene.is_none()
            && panel.loading.is_none()
            && self.project_root.is_some()
            && !self.project_switch_waiting
            && !self.quit_started;
        let rows = panel.model.rows.iter().enumerate().map(|(index, row)| {
            let row_box = div()
                .id(("npm-row", index))
                .debug_selector(move || format!("npm-row-{index}"))
                .flex()
                .items_center()
                .flex_shrink_0()
                .h(length(s.metric.tree_row_height))
                .px(length(s.space.step_2))
                .gap(length(s.space.step_1_5));
            match row {
                Row::Package {
                    name,
                    relative,
                    manager,
                } => row_box
                    .text_color(color(c.text_secondary))
                    .child(
                        svg()
                            .path("icons/package.svg")
                            .size(length(s.metric.icon_sm))
                            .text_color(color(c.text_secondary)),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(color(c.text_muted))
                            .text_size(length(s.typography.ui_xs.size))
                            .child(relative.clone()),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("npm-manager-{index}"))
                            .flex_shrink_0()
                            .text_color(color(c.text_muted))
                            .text_size(length(s.typography.ui_xs.size))
                            .child(*manager),
                    ),
                Row::Script { label, .. } => {
                    let target = format!("npm-run-{index}");
                    let tint = color(if can_run {
                        c.text_secondary
                    } else {
                        c.text_disabled
                    });
                    let play = div()
                        .id(("npm-run", index))
                        .debug_selector({
                            let target = target.clone();
                            move || target.clone()
                        })
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .size(length(s.metric.toolbar_button_height))
                        .rounded(length(s.radius.sm))
                        .child(
                            svg()
                                .path("icons/play.svg")
                                .size(length(s.metric.icon_sm))
                                .text_color(tint),
                        )
                        .when(can_run, |el| {
                            el.hover(|style| style.bg(color(c.fill_hover)))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.npm_scripts.model.select(index);
                                    this.run_npm_script(index, window, cx);
                                    cx.notify();
                                }))
                        });
                    row_box
                        .rounded(length(s.radius.sm))
                        .pl(length(s.space.step_5))
                        .text_color(color(c.text_primary))
                        .when(panel.model.selected == Some(index), |el| {
                            el.bg(color(c.editor_selection))
                        })
                        .when(panel.model.selected != Some(index), |el| {
                            el.hover(|style| style.bg(color(c.fill_hover)))
                        })
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            this.npm_scripts.model.select(index);
                            if event.click_count() == 2 {
                                this.run_npm_script(index, window, cx);
                            }
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w(length(s.space.step_0))
                                .truncate()
                                .child(label.clone()),
                        )
                        .child(self.tooltips.anchor(
                            &target,
                            Content::Text(if show_notice {
                                TRUST_NOTICE.into()
                            } else {
                                "Run script".into()
                            }),
                            play,
                            a,
                        ))
                }
            }
        });
        let content = if !panel.model.rows.is_empty() {
            div()
                .id("npm-scripts-list")
                .debug_selector(|| "npm-scripts-list".into())
                .flex()
                .flex_1()
                .min_h(length(s.space.step_0))
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(&panel.scroll)
                .bg(color(c.surface_chrome))
                .p(length(s.space.step_1_5))
                .children(rows)
                .into_any_element()
        } else if let Some(message) = panel.error {
            div()
                .debug_selector(|| "npm-scripts-error".into())
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_color(color(c.diag_error))
                .child(message)
                .into_any_element()
        } else if panel.loading.is_some() {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_color(color(c.text_muted))
                .child("Discovering npm scripts…")
                .into_any_element()
        } else {
            empty_panel(ToolWindowId::NpmScripts, a)
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .flex_shrink_0()
                    .h(length(s.metric.run_header_height))
                    .px(length(s.space.step_1_5))
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .bg(color(c.surface_chrome))
                    .child(
                        header_control(
                            "npm-refresh",
                            "Refresh",
                            "icons/refresh-cw.svg",
                            can_refresh || panel.scene.is_some(),
                            a,
                        )
                        .when(can_refresh, |el| {
                            el.on_click(cx.listener(|this, _, _, cx| this.refresh_npm_scripts(cx)))
                        }),
                    ),
            )
            .when(show_notice, |el| {
                el.child(
                    div()
                        .debug_selector(|| "npm-scripts-untrusted".into())
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .h(length(s.metric.run_header_height))
                        .gap(length(s.space.step_2))
                        .px(length(s.metric.dock_tab_padding_x))
                        .border_b(length(s.border.hairline))
                        .border_color(color(c.border_subtle))
                        .bg(color(c.surface_chrome))
                        .text_color(color(c.text_secondary))
                        .child(
                            svg()
                                .path("icons/shield-exclamation-point.svg")
                                .size(length(s.metric.icon_sm))
                                .text_color(color(c.diag_warning)),
                        )
                        .child(TRUST_NOTICE),
                )
            })
            .child(content)
            .into_any_element()
    }
}
