use std::{cmp::Reverse, collections::HashSet, path::Path};

use gpui::{App, Context, Div, KeyDownEvent, ScrollStrategy, Window, div, prelude::*};
use tempest_dap::{InspectorPort, InspectorProcess};

use crate::{
    foundation::Foundation,
    popup::Session,
    state::{
        fuzzy::{Match, RankedMatch, rank},
        inspector_offer::InspectorOffer,
        popup::{Item, Popup},
    },
    theme_adapter::{ThemeAdapter, color},
};

pub(crate) const QUERY_PLACEHOLDER: &str = "Filter Node processes or type host:port";

pub(crate) struct AttachPicker {
    generation: u64,
    rows: Vec<AttachRow>,
    terminal_rows: Vec<AttachRow>,
    scan_rows: Vec<AttachRow>,
    #[cfg(test)]
    rendered_rows: std::cell::Cell<usize>,
}

#[cfg(test)]
impl AttachPicker {
    pub(crate) fn rendered_rows(&self) -> usize {
        self.rendered_rows.get()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum AttachRow {
    Typed {
        target: Option<(String, u16)>,
    },
    Offer {
        title: String,
        target: InspectorOffer,
    },
    Process {
        pid: u32,
        command: String,
        host: String,
        port: Option<u16>,
    },
    Note(&'static str),
}

impl AttachRow {
    fn typed(query: &str) -> Self {
        let query = if query.trim().is_empty() {
            "9229"
        } else {
            query
        };
        Self::Typed {
            target: tempest_dap::parse_target(query),
        }
    }

    fn item(&self) -> Item {
        match self {
            Self::Typed { target } => Item {
                text: match target {
                    Some((host, port)) if host.contains(':') => {
                        format!("Attach to [{host}]:{port}")
                    }
                    Some((host, port)) => format!("Attach to {host}:{port}"),
                    None => "Attach to host:port — type an address".into(),
                },
                enabled: target.is_some(),
            },
            Self::Offer { title, target } => Item {
                text: format!("{title} · {}", target.address()),
                enabled: true,
            },
            Self::Process { command, port, .. } => Item {
                text: command.clone(),
                enabled: port.is_some(),
            },
            Self::Note(text) => Item {
                text: (*text).into(),
                enabled: false,
            },
        }
    }

    fn target(&self) -> Option<(String, u16)> {
        match self {
            Self::Typed { target } => target.clone(),
            Self::Offer { target, .. } => Some((target.host.clone(), target.port)),
            Self::Process { host, port, .. } => port.map(|port| (host.clone(), port)),
            Self::Note(_) => None,
        }
    }
}

fn combined_rows(terminal: &[AttachRow], scan: &[AttachRow]) -> Vec<AttachRow> {
    let rows = terminal.iter().chain(scan);
    let offered: HashSet<_> = rows
        .clone()
        .filter_map(|row| match row {
            AttachRow::Offer { target, .. } => Some(target.endpoint()),
            _ => None,
        })
        .collect();
    rows.filter(|row| {
        !matches!(
            row,
            AttachRow::Process { host, port: Some(port), .. }
                if offered.contains(&(host.as_str(), *port))
        )
    })
    .cloned()
    .collect()
}

pub(crate) fn process_rows(scan: Vec<InspectorProcess>, project_root: &Path) -> Vec<AttachRow> {
    if scan.is_empty() {
        return vec![AttachRow::Note("No Node.js processes with --inspect found")];
    }

    let canonical_root = project_root.canonicalize().ok();
    let project_relative = |path: &Path| {
        canonical_root
            .as_deref()
            .and_then(|root| path.strip_prefix(root).ok())
            .or_else(|| path.strip_prefix(project_root).ok())
            .map(Path::to_path_buf)
    };
    let mut rows = Vec::with_capacity(scan.len());
    for mut process in scan {
        let mut in_project = process
            .cwd
            .as_deref()
            .is_some_and(|cwd| project_relative(cwd).is_some());
        if let Some(index) = process.script_arg_index() {
            let script = Path::new(&process.argv[index]);
            let resolved = if script.is_absolute() {
                Some(script.to_path_buf())
            } else {
                process.cwd.as_ref().map(|cwd| cwd.join(script))
            };
            if let Some(resolved) = resolved {
                let resolved = resolved.canonicalize().unwrap_or(resolved);
                let relative = project_relative(&resolved);
                in_project = relative.is_some();
                if let Some(relative) = relative {
                    process.argv[index] = relative.to_string_lossy().into_owned();
                }
            }
        }
        if let Some(executable) = process.argv.first_mut()
            && let Some(basename) = Path::new(executable).file_name()
        {
            *executable = basename.to_string_lossy().into_owned();
        }
        let port = match process.inspector.port {
            InspectorPort::Fixed(port) => Some(port),
            InspectorPort::Random => None,
        };
        rows.push((
            in_project,
            process.pid,
            AttachRow::Process {
                pid: process.pid,
                command: process.argv.join(" "),
                host: process.inspector.host,
                port,
            },
        ));
    }
    rows.sort_by_key(|(in_project, pid, _)| (Reverse(*in_project), Reverse(*pid)));
    rows.into_iter().map(|(_, _, row)| row).collect()
}

pub(crate) fn items(rows: &[AttachRow], query: &str) -> Vec<Item> {
    std::iter::once(AttachRow::typed(query).item())
        .chain(rows.iter().map(AttachRow::item))
        .collect()
}

pub(crate) fn ranked(rows: &[AttachRow], query: &str) -> Vec<RankedMatch> {
    let query = query.trim();
    let numeric_query = bare_number(query).map(|number| number.to_string());
    let query = numeric_query.as_deref().unwrap_or(query);
    let labels: Vec<_> = rows
        .iter()
        .map(|row| match row {
            AttachRow::Process {
                command, pid, port, ..
            } => match port {
                Some(port) => format!("{command} {pid} {port}"),
                None => format!("{command} {pid}"),
            },
            row => row.item().text,
        })
        .collect();
    let mut matches = rank(query, labels.iter().map(String::as_str));
    matches.sort_by_key(|matched| !matches!(rows[matched.index], AttachRow::Offer { .. }));
    std::iter::once(RankedMatch {
        index: 0,
        matched: Match {
            score: 0,
            positions: Vec::new(),
        },
    })
    .chain(matches.into_iter().map(|mut matched| {
        if let AttachRow::Process { command, .. } = &rows[matched.index] {
            // PID and port are searchable but painted in a separate element.
            matched
                .matched
                .positions
                .retain(|range| range.end <= command.len());
        }
        matched.index += 1;
        matched
    }))
    .collect()
}

fn bare_number(query: &str) -> Option<u32> {
    query
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| query.parse().ok())
        .flatten()
}

fn refresh_rows(popup: &mut Session, rows: &[AttachRow], query: &str) {
    popup.state.items = items(rows, query).into();
    popup.state.set_ranked(query, ranked(rows, query));
    if let Some(number) = bare_number(query.trim()) {
        let mut matching_port = None;
        for (row, matched) in popup.state.filtered.iter().enumerate().skip(1) {
            if let AttachRow::Process {
                pid,
                port: Some(port),
                ..
            } = &rows[matched.index - 1]
            {
                if *pid == number {
                    matching_port = Some(row);
                    break;
                }
                if u32::from(*port) == number {
                    matching_port.get_or_insert(row);
                }
            }
        }
        if let Some(row) = matching_port {
            popup.state.select(row);
        }
    }
    if let Some(row) = popup.state.selected {
        popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
    }
}

impl Foundation {
    pub(crate) fn open_attach_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_root.is_none() {
            return;
        }
        if let Some(reason) = self.debug_start_disabled_reason() {
            self.show_attach_refusal(reason, cx);
            return;
        }
        self.open_attach_picker_with(None, window, cx);
    }

    pub(crate) fn open_attach_picker_with(
        &mut self,
        rows: Option<Vec<AttachRow>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.begin_popup(true, window, cx);
        let scan = rows.is_none();
        let scan_rows =
            rows.unwrap_or_else(|| vec![AttachRow::Note("Looking for Node.js processes…")]);
        let terminal_rows = self.terminal_offer_rows(cx);
        let rows = combined_rows(&terminal_rows, &scan_rows);
        let generation = self.popup_generation;
        let max_rows = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.popup = Some(Session {
            state: Popup::new(items(&rows, ""), max_rows),
            ..Session::empty(max_rows)
        });
        self.debug.attach_picker = Some(AttachPicker {
            generation,
            rows,
            terminal_rows,
            scan_rows,
            #[cfg(test)]
            rendered_rows: Default::default(),
        });
        // Tests exercise the action and inject scan results without reading host processes.
        if scan
            && !cfg!(test)
            && let Some(root) = self.project_root.clone()
        {
            let task = cx
                .background_executor()
                .spawn(async move { process_rows(tempest_dap::scan(), &root) });
            cx.spawn(async move |this, cx| {
                let rows = task.await;
                let _ = this.update(cx, |this, cx| this.apply_attach_scan(generation, rows, cx));
            })
            .detach();
        }
        cx.notify();
    }

    pub(crate) fn apply_attach_scan(
        &mut self,
        generation: u64,
        rows: Vec<AttachRow>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.popup_generation || !self.attach_picker_live() {
            return;
        }
        let picker = self.debug.attach_picker.as_mut().unwrap();
        let popup = self.popup.as_mut().unwrap();
        let query = self.line_input.as_ref().unwrap().text();
        picker.scan_rows = rows;
        picker.rows = combined_rows(&picker.terminal_rows, &picker.scan_rows);
        refresh_rows(popup, &picker.rows, &query);
        cx.notify();
    }

    fn terminal_offer_rows(&self, cx: &App) -> Vec<AttachRow> {
        self.terminal_inspector_offers(cx)
            .into_iter()
            .map(|(title, target)| AttachRow::Offer { title, target })
            .collect()
    }

    pub(crate) fn refresh_terminal_attach_offers(&mut self, cx: &App) {
        if !self.attach_picker_live() {
            return;
        }
        let terminal_rows = self.terminal_offer_rows(cx);
        let picker = self.debug.attach_picker.as_mut().unwrap();
        if picker.terminal_rows == terminal_rows {
            return;
        }
        picker.terminal_rows = terminal_rows;
        picker.rows = combined_rows(&picker.terminal_rows, &picker.scan_rows);
        let popup = self.popup.as_mut().unwrap();
        let query = self.line_input.as_ref().unwrap().text();
        refresh_rows(popup, &picker.rows, &query);
    }

    pub(crate) fn attach_picker_live(&self) -> bool {
        self.popup.is_some()
            && self
                .debug
                .attach_picker
                .as_ref()
                .is_some_and(|picker| picker.generation == self.popup_generation)
    }

    pub(crate) fn sync_attach_picker(&mut self) {
        let (Some(popup), Some(input), Some(picker)) =
            (&mut self.popup, &self.line_input, &self.debug.attach_picker)
        else {
            return;
        };
        let query = input.text();
        if popup.state.query() == query {
            return;
        }
        refresh_rows(popup, &picker.rows, &query);
    }

    pub(crate) fn attach_picker_detail(&self, index: usize, a: &ThemeAdapter) -> Option<Div> {
        let picker = self.debug.attach_picker.as_ref()?;
        #[cfg(test)]
        picker.rendered_rows.set(picker.rendered_rows.get() + 1);
        let AttachRow::Process { pid, port, .. } = picker.rows.get(index.checked_sub(1)?)? else {
            return None;
        };
        let text = match port {
            Some(port) => format!("pid {pid} · :{port}"),
            None => format!("pid {pid} · random port — type host:port"),
        };
        let colors = &a.theme.color;
        let selector = format!("attach-picker-detail-{text}");
        Some(
            div()
                .debug_selector(move || selector.clone())
                .flex_shrink_0()
                .font_features(crate::theme_adapter::tabular_figures())
                .text_color(color(if port.is_some() {
                    colors.text_muted
                } else {
                    colors.text_disabled
                }))
                .child(text),
        )
    }

    pub(crate) fn attach_picker_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        self.line_input.as_ref()?.composition()?;
        match event.keystroke.key.as_str() {
            "escape" => self.clear_composition(),
            "tab" => self.commit_composition(),
            _ => return None,
        }
        self.sync_attach_picker();
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        Some(true)
    }

    pub(crate) fn accept_attach_picker_row(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picker = self.debug.attach_picker.as_ref().unwrap();
        let target = if let Some(index) = index.checked_sub(1) {
            if index < picker.terminal_rows.len()
                && !self.terminal_offer_rows(cx).contains(&picker.rows[index])
            {
                self.refresh_terminal_attach_offers(cx);
                cx.notify();
                return;
            }
            picker.rows.get(index).and_then(AttachRow::target)
        } else {
            let query = self.popup.as_ref().unwrap().state.query();
            AttachRow::typed(query).target()
        };
        if let Some((host, port)) = target {
            self.close_popup(window, cx);
            if let Err(reason) = self.start_attach(host, port, window, cx) {
                self.show_attach_refusal(reason, cx);
            }
        }
    }

    pub(crate) fn show_attach_refusal(&mut self, reason: &str, cx: &mut Context<Self>) {
        self.debug.controller.failure = Some(reason.into());
        cx.notify();
    }
}
