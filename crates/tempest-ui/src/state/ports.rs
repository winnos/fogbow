use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
};

use tempest_process::ports::{Listener, MAX_LISTENERS};

use super::{runs::RunId, url_scan};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Source {
    Run(RunId),
    Watcher(Option<RunId>),
    Terminal,
    Tests,
    Debugger,
    Perf,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Root {
    pub(crate) pid: u32,
    pub(crate) source: Source,
    pub(crate) url: Option<String>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Row {
    pub(crate) port: u16,
    pub(crate) addresses: Vec<IpAddr>,
    pub(crate) process: String,
    pub(crate) pid: u32,
    pub(crate) source: Source,
    pub(crate) root_pid: u32,
    pub(crate) url: String,
}

pub(crate) fn merge(listeners: Vec<Listener>, roots: &BTreeMap<u32, &Root>) -> Vec<Row> {
    let mut by_port = BTreeMap::<u16, (Row, bool)>::new();
    for listener in listeners {
        let Some(root) = roots.get(&listener.pid) else {
            continue;
        };
        let port = listener.port;
        let address = listener.address;
        let printed = root.url.as_deref().and_then(|url| {
            if matches!(root.source, Source::Run(_)) {
                url_scan::listener_url(url, address, port)
            } else {
                None
            }
        });
        let (row, has_printed) = by_port.entry(port).or_insert_with(|| {
            (
                Row {
                    port,
                    addresses: Vec::new(),
                    process: listener.name.clone(),
                    pid: listener.pid,
                    source: root.source,
                    root_pid: root.pid,
                    url: printed.map_or_else(
                        || {
                            if address.is_unspecified() || address.is_loopback() {
                                format!("http://localhost:{port}")
                            } else {
                                format!("http://{}", SocketAddr::new(address, port))
                            }
                        },
                        str::to_owned,
                    ),
                },
                printed.is_some(),
            )
        });
        if let Some(url) = printed
            && !*has_printed
        {
            row.process = listener.name;
            row.pid = listener.pid;
            row.source = root.source;
            row.root_pid = root.pid;
            row.url = url.to_owned();
            *has_printed = true;
        }
        if let Err(index) = row.addresses.binary_search(&listener.address) {
            row.addresses.insert(index, listener.address);
        }
    }
    by_port
        .into_values()
        .take(MAX_LISTENERS)
        .map(|(row, _)| row)
        .collect()
}

pub(crate) fn replace_rows(rows: &mut Vec<Row>, next: Vec<Row>) -> bool {
    if *rows == next {
        return false;
    }
    *rows = next;
    true
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Trigger {
    RootsChanged,
    Timer,
    Popover,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Decision {
    Start,
    Coalesce,
    Skip,
}

#[derive(Default)]
pub(crate) struct Scheduler {
    in_flight: bool,
    pending: Option<Trigger>,
    power_save: bool,
    pub(crate) scans_started: u64,
}

impl Scheduler {
    pub(crate) fn set_power_save(&mut self, on: bool) -> bool {
        let changed = self.power_save != on;
        self.power_save = on;
        if on && self.pending != Some(Trigger::Popover) {
            self.pending = None;
        }
        changed
    }

    pub(crate) fn allows(&self, trigger: Trigger) -> bool {
        !self.power_save || trigger == Trigger::Popover
    }

    pub(crate) fn request(&mut self, trigger: Trigger, has_roots: bool) -> Decision {
        if !self.allows(trigger) || !has_roots {
            return Decision::Skip;
        }
        if self.in_flight {
            if self.pending != Some(Trigger::Popover) {
                self.pending = Some(trigger);
            }
            return Decision::Coalesce;
        }
        self.in_flight = true;
        self.scans_started += 1;
        Decision::Start
    }

    pub(crate) fn finish(&mut self) -> Option<Trigger> {
        self.in_flight = false;
        self.pending.take()
    }

    pub(crate) fn in_flight(&self) -> bool {
        self.in_flight
    }

    pub(crate) fn should_poll(&self, has_live_roots: bool) -> bool {
        has_live_roots && !self.in_flight && !self.power_save
    }
}
