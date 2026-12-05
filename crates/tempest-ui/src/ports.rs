use std::{collections::BTreeMap, time::Duration};

use gpui::{App, Context, Task};
use tempest_process::ports::{self as native, MAX_PIDS};

use crate::{
    foundation::Foundation,
    state::ports::{Decision, Root, Row, Scheduler, Source, Trigger, merge, replace_rows},
};

const POLL_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct Host {
    roots: Vec<Root>,
    pub(crate) rows: Vec<Row>,
    scheduler: Scheduler,
    timer: Option<Task<()>>,
    #[cfg(test)]
    test_roots: Vec<u32>,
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
            roots.extend(panel.read(cx).live().map(|(_, pid)| Root {
                pid: pid as u32,
                source: Source::Terminal,
                url: None,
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
        let roots = self.port_roots(cx);
        if self.status_items.ports.roots != roots {
            self.schedule_ports(roots, Trigger::RootsChanged, cx);
        }
    }

    fn request_ports_scan(&mut self, trigger: Trigger, cx: &mut Context<Self>) {
        let roots = self.port_roots(cx);
        self.schedule_ports(roots, trigger, cx);
    }

    fn schedule_ports(&mut self, roots: Vec<Root>, trigger: Trigger, cx: &mut Context<Self>) {
        let host = &mut self.status_items.ports;
        host.timer = None;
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
            let _ = this.update(cx, |this, cx| this.finish_ports_scan(roots, rows, live, cx));
        })
        .detach();
    }

    fn finish_ports_scan(
        &mut self,
        roots: Vec<Root>,
        rows: Vec<Row>,
        live: bool,
        cx: &mut Context<Self>,
    ) {
        let host = &mut self.status_items.ports;
        let current = roots == host.roots;
        if current && replace_rows(&mut host.rows, rows) {
            cx.notify();
        }
        if let Some(trigger) = host.scheduler.finish() {
            self.request_ports_scan(trigger, cx);
        } else if host.scheduler.should_poll(current && live) {
            let timer = cx.background_executor().timer(POLL_INTERVAL);
            host.timer = Some(cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |this, cx| this.request_ports_scan(Trigger::Timer, cx));
            }));
        }
    }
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
