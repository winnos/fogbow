use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use futures::{FutureExt, future::BoxFuture};
use gpui::{prelude::*, *};
use tempest_process::{
    Running, Spec,
    ports::{self as native, MAX_PIDS},
};

use crate::{
    foundation::Foundation,
    state::{
        dock::ToolWindowId,
        label::single_line,
        ports::{Decision, Root, Row, Scheduler, Source, Trigger, merge, replace_rows},
        tooltip::Rect,
        url_scan,
    },
    status_items::PORTS,
    status_popover::{Kind, Panel},
    theme_adapter::{ThemeAdapter, color, length},
};

const POLL_INTERVAL: Duration = Duration::from_secs(5);
const PERF_LISTENER_COUNT: usize = 8;
const PERF_LISTENER_STARTUP_POLL: Duration = Duration::from_millis(30);
const EMPTY: &str = "No listening ports from processes Tempest started";

#[derive(Default)]
pub(crate) struct Host {
    roots: Vec<Root>,
    pub(crate) rows: Vec<Row>,
    scheduler: Scheduler,
    timer: Option<Task<()>>,
    perf_listener: Option<Running>,
    #[cfg(test)]
    test_roots: Vec<u32>,
    #[cfg(test)]
    rows_built: usize,
}

impl Host {
    pub(crate) fn scan_in_flight(&self) -> bool {
        self.scheduler.in_flight()
    }

    pub(crate) fn scans_started(&self) -> u64 {
        self.scheduler.scans_started
    }

    pub(crate) fn signal_perf_listener(&self) {
        if let Some(listener) = &self.perf_listener {
            listener.killer().kill();
        }
    }

    pub(crate) fn shutdown_perf_listener(&mut self, cx: &App) -> Option<BoxFuture<'static, ()>> {
        let listener = self.perf_listener.take()?;
        Some(
            cx.background_executor()
                .spawn(async move {
                    listener.killer().kill_now_and_wait(Duration::from_secs(3));
                })
                .boxed(),
        )
    }
}

impl Foundation {
    pub(crate) fn start_perf_port_scan(&mut self, cx: &mut Context<Self>) -> Option<()> {
        let cwd = self.project_root.clone()?;
        let command = format!(
            "i=0; while [ \"$i\" -lt {PERF_LISTENER_COUNT} ]; do /usr/bin/nc -l 127.0.0.1 0 & i=$((i + 1)); done; wait"
        );
        let listener = tempest_process::spawn(&Spec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), command.into()],
            cwd,
            env: Vec::new(),
            env_remove: Vec::new(),
        })
        .inspect_err(|error| log::error!("cannot start Power Save port fixture: {error}"))
        .ok()?;
        self.status_items.ports.perf_listener = Some(listener);
        self.trigger_perf_port_scan(cx);
        Some(())
    }

    pub(crate) fn trigger_perf_port_scan(&mut self, cx: &mut Context<Self>) {
        self.request_ports_scan(Trigger::RootsChanged, cx);
    }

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
        if let Some(listener) = &self.status_items.ports.perf_listener {
            roots.push(Root {
                pid: listener.killer().pid(),
                source: Source::Perf,
                url: None,
            });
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
        let measuring = host.perf_listener.is_some();
        let scan = cx.background_executor().spawn(async move {
            let started = measuring.then(Instant::now);
            let (rows, live) = scan_ports(&roots);
            let elapsed_ms = started.map(|start| start.elapsed().as_secs_f64() * 1000.);
            (roots, rows, live, elapsed_ms)
        });
        cx.spawn(async move |this, cx| {
            let (roots, rows, live, elapsed_ms) = scan.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_ports_scan(roots, rows, live, elapsed_ms, trigger, cx)
            });
        })
        .detach();
    }

    fn finish_ports_scan(
        &mut self,
        roots: Vec<Root>,
        rows: Vec<Row>,
        live: bool,
        elapsed_ms: Option<f64>,
        trigger: Trigger,
        cx: &mut Context<Self>,
    ) {
        let power_save = self.power_save();
        let host = &mut self.status_items.ports;
        let current = roots == host.roots;
        let mut interval = POLL_INTERVAL;
        if let Some(elapsed_ms) = elapsed_ms
            && current
            && !power_save
        {
            let listeners = rows.iter().filter(|row| row.source == Source::Perf).count();
            if crate::measurement::record(|m| {
                m.power_save.as_mut().is_some_and(|readings| {
                    if listeners == PERF_LISTENER_COUNT {
                        readings.ports_scan_ms.get_or_insert(elapsed_ms);
                    }
                    readings.ports_scan_ms.is_none()
                })
            }) == Some(true)
            {
                interval = PERF_LISTENER_STARTUP_POLL;
            }
        }
        if current
            && (!power_save || trigger == Trigger::Popover)
            && replace_rows(&mut host.rows, rows)
        {
            cx.notify();
        }
        if let Some(trigger) = host.scheduler.finish() {
            self.request_ports_scan(trigger, cx);
        } else if !power_save && host.scheduler.should_poll(current && live) {
            let timer = cx.background_executor().timer(interval);
            host.timer = Some(cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |this, cx| this.request_ports_scan(Trigger::Timer, cx));
            }));
        }
    }

    pub(crate) fn toggle_ports_popover(&mut self, cx: &mut Context<Self>) {
        if let Some(anchor) = self.tooltips.bounds_for(PORTS) {
            self.toggle_ports_popover_at(anchor, cx);
        }
    }

    pub(crate) fn toggle_ports_popover_at(&mut self, anchor: Rect, cx: &mut Context<Self>) {
        if self.toggle_status_popover(Kind::Ports, anchor, cx) {
            self.request_ports_scan(Trigger::Popover, cx);
        }
    }

    pub(crate) fn render_ports_popover(
        &self,
        panel: &Panel,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let host = &self.status_items.ports;
        panel.render(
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
        )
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
            Source::Perf => "Performance workload",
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
                    if let Some(url) = url_scan::listener_browser_url(&url) {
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
            Source::Perf => return,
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
