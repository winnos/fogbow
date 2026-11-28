use gpui::{Context, KeyDownEvent, ScrollStrategy, Window};

use crate::{
    foundation::Foundation,
    popup::Session,
    state::{
        fuzzy::{Match, RankedMatch, rank},
        popup::{Item, Popup},
    },
    theme_adapter::ThemeAdapter,
};

pub(crate) struct AttachPicker {
    generation: u64,
    rows: Vec<AttachRow>,
}

pub(crate) enum AttachRow {
    Typed { target: Option<(String, u16)> },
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
        }
    }

    fn target(&self) -> Option<(String, u16)> {
        match self {
            Self::Typed { target } => target.clone(),
        }
    }
}

pub(crate) fn items(rows: &[AttachRow], query: &str) -> Vec<Item> {
    std::iter::once(AttachRow::typed(query).item())
        .chain(rows.iter().map(AttachRow::item))
        .collect()
}

pub(crate) fn ranked(rows: &[AttachRow], query: &str) -> Vec<RankedMatch> {
    let labels: Vec<_> = rows.iter().map(|row| row.item().text).collect();
    let matches = rank(query, labels.iter().map(String::as_str));
    std::iter::once(RankedMatch {
        index: 0,
        matched: Match {
            score: 0,
            positions: Vec::new(),
        },
    })
    .chain(matches.into_iter().map(|mut matched| {
        matched.index += 1;
        matched
    }))
    .collect()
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
        let rows = rows.unwrap_or_default();
        let max_rows = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.popup = Some(Session {
            state: Popup::new(items(&rows, ""), max_rows),
            ..Session::empty(max_rows)
        });
        self.debug.attach_picker = Some(AttachPicker {
            generation: self.popup_generation,
            rows,
        });
        cx.notify();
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
        popup.state.items = items(&picker.rows, &query).into();
        popup.state.set_ranked(&query, ranked(&picker.rows, &query));
        if let Some(row) = popup.state.selected {
            popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
        }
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

    fn show_attach_refusal(&mut self, reason: &str, cx: &mut Context<Self>) {
        self.debug.controller.failure = Some(reason.into());
        cx.notify();
    }
}
