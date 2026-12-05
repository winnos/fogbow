use std::{collections::BTreeMap, time::Duration};

use gpui::{prelude::*, *};
use tempest_process::ports::{self as native, MAX_PIDS};

use crate::{
    foundation::Foundation,
    state::{
        dock::ToolWindowId,
        label::single_line,
        ports::{Decision, Root, Row, Scheduler, Source, Trigger, merge, replace_rows},
        url_scan,
    },
    status_items::PORTS,
    status_popover::Panel,
    theme_adapter::{ThemeAdapter, color, length},
};

const POLL_INTERVAL: Duration = Duration::from_secs(5);
const EMPTY: &str = "No listening ports from processes Tempest started";

#[derive(Default)]
pub(crate) struct Host {
    roots: Vec<Root>,
    pub(crate) rows: Vec<Row>,
    scheduler: Scheduler,
    timer: Option<Task<()>>,
    popover: Option<Panel>,
    #[cfg(test)]
    test_roots: Vec<u32>,
    #[cfg(test)]
    rows_built: usize,
}

#[cfg(test)]
impl Host {
    pub(crate) fn scans_started(&self) -> u64 {
        self.scheduler.scans_started
    }
}

impl Foundation {
    fn port_roots(&self, cx: &App) -> Vec<Root> {
        if self.quit_started || self.project_switch_waiting {
            return Vec::new();
        }
        let mut roots = Vec::new();
        roots.extend(self.runs.run_pids().map(|(id, pid)| Root {
            pid,
            source: Source::Run(id),
            url: self.runs.model.get(id).and_then(|run| run.url.clone()),
        }));
        roots.extend(
            self.file_watchers
                .job_pids()
                .into_iter()
                .map(|(pid, id)| Root {
                    pid,
                    source: Source::Watcher(id),
                    url: None,
                }),
        );
        if let Some(panel) = &self.terminal {
            roots.extend(panel.read(cx).sessions.iter().filter_map(|session| {
                Some(Root {
                    pid: session.live_group()? as u32,
                    source: Source::Terminal,
                    url: None,
                })
            }));
        }
        for (pid, source) in [
            (self.tests.run_pid(), Source::Tests),
            (self.debug.adapter_pid(), Source::Debugger),
        ] {
            if let Some(pid) = pid {
                roots.push(Root {
                    pid,
                    source,
                    url: None,
                });
            }
        }
        #[cfg(test)]
        roots.extend(self.status_items.ports.test_roots.iter().map(|&pid| Root {
            pid,
            source: Source::Tests,
            url: None,
        }));
        roots
    }

    pub(crate) fn sync_ports(&mut self, cx: &mut Context<Self>) {
        let power_save = self.power_save();
        let host = &mut self.status_items.ports;
        let changed = host.scheduler.set_power_save(power_save);
        if power_save {
            host.timer = None;
            return;
        }
        let roots = self.port_roots(cx);
        if changed || self.status_items.ports.roots != roots {
            self.schedule_ports(roots, Trigger::RootsChanged, cx);
        }
    }

    fn request_ports_scan(&mut self, trigger: Trigger, cx: &mut Context<Self>) {
        let roots = self.port_roots(cx);
        self.schedule_ports(roots, trigger, cx);
    }

    fn schedule_ports(&mut self, roots: Vec<Root>, trigger: Trigger, cx: &mut Context<Self>) {
        let power_save = self.power_save();
        let host = &mut self.status_items.ports;
        host.timer = None;
        host.scheduler.set_power_save(power_save);
        if !host.scheduler.allows(trigger) {
            return;
        }
        host.roots = roots;
        if host.roots.is_empty() && replace_rows(&mut host.rows, Vec::new()) {
            cx.notify();
        }
        if host.scheduler.request(trigger, !host.roots.is_empty()) != Decision::Start {
            return;
        }
        let roots = host.roots.clone();
        let scan = cx.background_executor().spawn(async move {
            let (rows, live) = scan_ports(&roots);
            (roots, rows, live)
        });
        cx.spawn(async move |this, cx| {
            let (roots, rows, live) = scan.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_ports_scan(roots, rows, live, trigger, cx)
            });
        })
        .detach();
    }

    fn finish_ports_scan(
        &mut self,
        roots: Vec<Root>,
        rows: Vec<Row>,
        live: bool,
        trigger: Trigger,
        cx: &mut Context<Self>,
    ) {
        let power_save = self.power_save();
        let host = &mut self.status_items.ports;
        let current = roots == host.roots;
        if current
            && (!power_save || trigger == Trigger::Popover)
            && replace_rows(&mut host.rows, rows)
        {
            cx.notify();
        }
        if let Some(trigger) = host.scheduler.finish() {
            self.request_ports_scan(trigger, cx);
        } else if !power_save && host.scheduler.should_poll(current && live) {
            let timer = cx.background_executor().timer(POLL_INTERVAL);
            host.timer = Some(cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |this, cx| this.request_ports_scan(Trigger::Timer, cx));
            }));
        }
    }

    pub(crate) fn toggle_ports_popover(&mut self, cx: &mut Context<Self>) {
        if self.close_status_popover(cx) || self.action_context().dialog_open {
            return;
        }
        let Some(anchor) = self.tooltips.bounds_for(PORTS) else {
            return;
        };
        self.commit_composition();
        self.tooltips.hide_on_input();
        self.status_items.ports.popover = Some(Panel::new(anchor));
        self.request_ports_scan(Trigger::Popover, cx);
        cx.notify();
    }

    pub(crate) fn close_status_popover(&mut self, cx: &mut Context<Self>) -> bool {
        if self.status_items.ports.popover.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    pub(crate) fn render_ports_popover(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let host = &self.status_items.ports;
        Some(host.popover.as_ref()?.render(
            a,
            window,
            host.rows.len(),
            EMPTY,
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                #[cfg(test)]
                {
                    this.status_items.ports.rows_built += range.len();
                }
                let a = cx.global::<ThemeAdapter>();
                range
                    .filter_map(|index| {
                        this.status_items
                            .ports
                            .rows
                            .get(index)
                            .map(|row| (index, row))
                    })
                    .map(|(index, row)| this.port_row(index, row, a, cx))
                    .collect()
            }),
            cx.listener(|this, _, _, cx| {
                this.close_status_popover(cx);
                cx.stop_propagation();
            }),
        ))
    }

    fn port_row(
        &self,
        index: usize,
        row: &Row,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let port = row.port;
        let source = row.source;
        let root_pid = row.root_pid;
        let source_label = match source {
            Source::Run(_) => "Run",
            Source::Watcher(_) => "Watcher",
            Source::Terminal => "Terminal",
            Source::Tests => "Tests",
            Source::Debugger => "Debugger",
        };
        let url = row.url.clone();
        let copy = url.clone();
        div()
            .id(("ports-row", index))
            .debug_selector(move || format!("ports-row-{index}"))
            .flex()
            .items_center()
            .h(length(s.metric.menu_row_height))
            .w_full()
            .px(length(s.metric.menu_row_padding_x))
            .gap(length(s.space.step_1))
            .rounded(length(s.radius.sm))
            .text_size(length(s.typography.ui_sm.size))
            .text_color(color(c.text_primary))
            .hover(|style| style.bg(color(c.fill_hover)))
            .child(
                div()
                    .id(("ports-source", index))
                    .debug_selector(move || format!("ports-source-{index}"))
                    .flex()
                    .flex_1()
                    .min_w(Pixels::ZERO)
                    .h_full()
                    .items_center()
                    .gap(length(s.space.step_2))
                    .overflow_hidden()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus_port_source(source, root_pid, window, cx);
                    }))
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_features(crate::theme_adapter::tabular_figures())
                            .child(format!(":{port}")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(Pixels::ZERO)
                            .truncate()
                            .child(single_line(&row.process)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(color(c.text_muted))
                            .child(format!("{} · {source_label}", row.pid)),
                    ),
            )
            .child(
                port_action("ports-open", index, "Open in Browser", a).on_click(move |_, _, cx| {
                    if let Some(url) = url_scan::browser_url(&url) {
                        cx.open_url(&url);
                    }
                }),
            )
            .child(
                port_action("ports-copy", index, "Copy URL", a).on_click(move |_, _, cx| {
                    crate::clipboard_history::write(ClipboardItem::new_string(copy.clone()), cx);
                }),
            )
            .when_some(
                match source {
                    Source::Run(id) => Some(id),
                    _ => None,
                },
                |el, id| {
                    el.child(
                        port_action("ports-stop", index, "Stop", a).on_click(cx.listener(
                            move |this, _, _, cx| {
                                // A paused row may belong to a Run that has since restarted.
                                if this.runs.run_pids().any(|root| root == (id, root_pid)) {
                                    this.stop_run(id, cx);
                                }
                            },
                        )),
                    )
                },
            )
    }

    fn focus_port_source(
        &mut self,
        source: Source,
        root_pid: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_status_popover(cx);
        let dock = match source {
            Source::Run(id) | Source::Watcher(Some(id)) => {
                self.runs.model.activate(id);
                ToolWindowId::Run
            }
            Source::Watcher(None) => ToolWindowId::Run,
            Source::Terminal => {
                let index = self.terminal.as_ref().and_then(|panel| {
                    panel.read(cx).sessions.iter().position(|session| {
                        session.live_group().map(|pid| pid as u32) == Some(root_pid)
                    })
                });
                if let Some(index) = index {
                    self.activate_terminal_session(index, window, cx);
                }
                ToolWindowId::Terminal
            }
            Source::Tests => ToolWindowId::Tests,
            Source::Debugger => ToolWindowId::Debug,
        };
        self.show_tool_window(dock, window, cx);
    }
}

fn port_action(
    selector: &'static str,
    index: usize,
    label: &'static str,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    div()
        .id((selector, index))
        .debug_selector(move || format!("{selector}-{index}"))
        .flex_shrink_0()
        .px(length(a.scales.space.step_1))
        .rounded(length(a.scales.radius.sm))
        .cursor_pointer()
        .text_color(color(a.theme.color.text_secondary))
        .hover(|style| style.bg(color(a.theme.color.fill_active)))
        .child(label)
}

fn scan_ports(roots: &[Root]) -> (Vec<Row>, bool) {
    let mut by_pid = BTreeMap::new();
    let mut pids = Vec::new();
    'roots: for root in roots {
        for pid in native::tree(&[root.pid]) {
            if let std::collections::btree_map::Entry::Vacant(entry) = by_pid.entry(pid) {
                entry.insert(root);
                pids.push(pid);
                if pids.len() == MAX_PIDS {
                    break 'roots;
                }
            }
        }
    }
    (merge(native::listeners(&pids), &by_pid), !pids.is_empty())
}

#[cfg(test)]
#[path = "ports_tests.rs"]
mod tests;
