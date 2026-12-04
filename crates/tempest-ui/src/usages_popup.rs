//! A caret-anchored view of a single references answer.
use crate::{
    actions,
    anchored::AnchoredLayer,
    find_usages::{ClassifiedUsages, UNSUPPORTED, refresh_usage_scope, symbol_at},
    find_window::{Focus, OccurrencePosition, result_label},
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        anchored::{Side, room},
        documents::DocumentId,
        find_results::{Source, UsageValidity},
        find_usages::{
            PopupRow, PopupSession, PopupStatus, Scope, USAGE_PAGE, UsageQuery, popup_rows,
        },
        popup::{Effect, Item, Popup},
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};
use gpui::{prelude::*, *};
use std::{
    cell::Cell,
    collections::HashSet,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tempest_lsp::lifecycle::State;
use tempest_scopes::{BuiltIn, Membership, ScopeRef};
use tempest_syntax::UsageKind;

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(ActionId::ShowUsages.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::ShowUsages, window, cx| {
            this.open_usages_popup(window, cx);
        }))
    })
}

pub(crate) struct Session {
    pub model: PopupSession,
    pub rows: Vec<PopupRow>,
    pub bounds: Rc<Cell<Rect>>,
    cancelled: Arc<AtomicBool>,
    task: Option<Task<()>>,
    pending_origin: Option<(DocumentId, u64)>,
    lens_anchor: Option<Rect>,
    last_named_scope: ScopeRef,
    membership: Option<Membership>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Foundation {
    pub(crate) fn open_usages_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let context = self.action_context();
        if !ActionId::ShowUsages.spec().enabled(&context, true) || self.menu.is_some() {
            return;
        }
        self.commit_composition();
        self.flush_pending_command(cx);
        self.break_edit_run();
        if let Some(doc) = self.documents.active() {
            self.open_usages_popup_at(doc.selections.selections[0].head, None, window, cx);
        }
    }

    pub(crate) fn open_usages_popup_at(
        &mut self,
        byte: usize,
        lens_anchor: Option<Rect>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some((origin, symbol)) = doc
            .key()
            .zip(doc.buffer.as_ref().and_then(|b| symbol_at(b, byte)))
        else {
            return;
        };
        let query = UsageQuery {
            symbol,
            origin: origin.clone(),
            byte,
            scope: Scope::PROJECT_FILES,
        };
        let origin = (doc.id, doc.version);
        self.begin_usages_popup(query, Some(origin), window, cx);
        self.popup
            .as_mut()
            .unwrap()
            .usages
            .as_mut()
            .unwrap()
            .lens_anchor = lens_anchor;
        self.sync_usages_popup(cx);
    }

    pub(crate) fn begin_usages_popup(
        &mut self,
        mut query: UsageQuery,
        pending_origin: Option<(DocumentId, u64)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_completion();
        self.close_signature();
        self.stop_hover_documentation();
        let membership = self.usage_membership(&mut query.scope);
        let last_named_scope = match &query.scope {
            Scope::Named(scope) => scope.clone(),
            Scope::AllPlaces => ScopeRef::BuiltIn(BuiltIn::ProjectFiles),
        };
        self.begin_popup(false, window, cx);
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.popup = Some(crate::popup::Session {
            state: Popup::list_only(Vec::new(), max),
            usages: Some(Session {
                model: PopupSession {
                    query,
                    status: PopupStatus::Analysing,
                    files: Arc::from([]),
                    shown: USAGE_PAGE,
                    capped: false,
                    incomplete: false,
                },
                rows: Vec::new(),
                bounds: Rc::default(),
                cancelled: Arc::default(),
                task: None,
                pending_origin,
                lens_anchor: None,
                last_named_scope,
                membership,
            }),
            ..crate::popup::Session::empty(max)
        });
        cx.notify();
    }

    pub(crate) fn sync_usages_popup(&mut self, cx: &mut Context<Self>) {
        let session = self.popup.as_ref().unwrap().usages.as_ref().unwrap();
        let Some((id, version)) = session.pending_origin else {
            return;
        };
        if !matches!(session.model.status, PopupStatus::Analysing) {
            return;
        }
        match self.lsp_status.state.as_ref() {
            Some(State::Starting) => {}
            Some(State::Ready { .. }) => {
                let Some((server, connection)) = self
                    .lsp_status
                    .server
                    .zip(self.lsp_status.connection.as_ref())
                else {
                    return;
                };
                if !connection.capabilities.references {
                    self.finish_usages_popup(Err(UNSUPPORTED.into()), cx);
                    return;
                }
                let origin = &session.model.query.origin;
                let doc = self.documents.active().filter(|doc| {
                    doc.id == id
                        && doc.version == version
                        && doc.key() == Some(origin)
                        && self.lsp_attached.get(&id) == Some(origin)
                });
                if let Some(doc) = doc {
                    if self
                        .lsp_versions
                        .get(&(server, origin.clone()))
                        .is_some_and(|(local, _)| *local == doc.version)
                    {
                        self.start_usages_popup(cx);
                    }
                } else {
                    self.finish_usages_popup(
                        Err("The usages origin is no longer available".into()),
                        cx,
                    );
                }
            }
            Some(State::Stopped(reason) | State::NotFound(reason)) => {
                self.finish_usages_popup(Err(reason.clone()), cx);
            }
            None => {
                self.finish_usages_popup(Err("The language server stopped".into()), cx);
            }
        }
    }

    fn start_usages_popup(&mut self, cx: &mut Context<Self>) {
        let session = self.popup.as_mut().unwrap().usages.as_mut().unwrap();
        session.pending_origin = None;
        session.model.status = PopupStatus::Loading;
        let query = session.model.query.clone();
        let cancelled = session.cancelled.clone();
        let (request, task) = match self.request_usages(&query, cancelled, cx) {
            Ok(request) => request,
            Err(error) => {
                self.finish_usages_popup(Err(error), cx);
                return;
            }
        };
        let generation = self.popup_generation;
        let task = cx.spawn(async move |this, cx| {
            let answer = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.popup_generation != generation {
                    return;
                }
                let server = this.lsp_status.connection.as_ref().map(|c| c.generation);
                let answer = if request.is_current(&this.documents, server, this.lsp_epoch) {
                    answer
                } else {
                    let keymap = actions::effective_keymap(cx);
                    let key = keymap.effective_shortcut(ActionId::ShowUsages);
                    Err(key.map_or_else(
                        || "The file or language server changed. Reopen Show Usages.".into(),
                        |key| {
                            format!(
                                "The file or language server changed. Reopen Show Usages ({}).",
                                key.text()
                            )
                        },
                    ))
                };
                this.finish_usages_popup(answer, cx);
            });
        });
        self.popup.as_mut().unwrap().usages.as_mut().unwrap().task = Some(task);
    }

    pub(crate) fn finish_usages_popup(
        &mut self,
        answer: Result<ClassifiedUsages, String>,
        cx: &mut Context<Self>,
    ) {
        let popup = self.popup.as_mut().unwrap();
        let session = popup.usages.as_mut().unwrap();
        match answer {
            Ok(answer) => {
                session.model.files = answer.files;
                session.model.capped = answer.capped;
                session.model.incomplete = self.lsp_status.has_progress();
                update_rows(popup, None);
                let session = popup.usages.as_ref().unwrap();
                if session.lens_anchor.is_some()
                    && !session.model.capped
                    && let [PopupRow::Usage { file, occurrence }] = session.rows.as_slice()
                    && session
                        .model
                        .files
                        .iter()
                        .map(|file| file.usages.len())
                        .sum::<usize>()
                        == 1
                    && session.model.files[*file].usages[*occurrence].usage_validity
                        == UsageValidity::Current
                {
                    self.accept_single_lens_usage(cx);
                }
            }
            Err(error) => {
                session.model.status = if error == UNSUPPORTED {
                    PopupStatus::Unsupported
                } else {
                    PopupStatus::Failed(error)
                };
            }
        }
        cx.notify();
    }

    fn accept_single_lens_usage(&self, cx: &mut Context<Self>) {
        let generation = self.popup_generation;
        let owner = cx.entity().downgrade();
        cx.defer(move |cx| {
            for handle in cx.windows() {
                let _ = cx.update_window(handle, |_, window, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        if this.popup_generation == generation
                            && this.focus_handle.is_focused(window)
                        {
                            this.accept_usages_popup_row(0, window, cx);
                        }
                    });
                });
            }
        });
    }

    pub(crate) fn usages_popup_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if key == "f7" && modifiers.alt && !modifiers.control && !modifiers.shift && !event.is_held
        {
            if modifiers.platform {
                let session = self.popup.as_mut().unwrap().usages.as_mut().unwrap();
                let scope = match &session.model.query.scope {
                    Scope::AllPlaces => Scope::Named(session.last_named_scope.clone()),
                    Scope::Named(scope) => {
                        session.last_named_scope = scope.clone();
                        Scope::AllPlaces
                    }
                };
                self.set_popup_usage_scope(scope, cx);
            } else {
                self.handoff_popup_usages(window, cx);
            }
            return true;
        }
        if modifiers.platform || modifiers.alt || modifiers.control || modifiers.shift {
            return true;
        }
        let popup = self.popup.as_mut().unwrap();
        match popup.state.key(key) {
            Effect::Move => {
                if let Some(row) = popup.state.selected {
                    popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
                }
                cx.notify();
            }
            Effect::Accept(row) => self.accept_usages_popup_row(row, window, cx),
            Effect::Close => self.close_popup(window, cx),
            Effect::None => {}
        }
        true
    }

    fn handoff_popup_usages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.popup.as_ref().unwrap().usages.as_ref().unwrap();
        if !results_available(&session.model.status) {
            return;
        }
        let query = session.model.query.clone();
        let files = session.model.files.clone();
        let capped = session.model.capped;
        self.close_popup(window, cx);
        self.begin_find_session(Source::Usages(query), Focus::Tree, window, cx);
        let tab = self.find_window.window.active_mut().unwrap();
        tab.usage_answer = Some((files, capped));
        let id = tab.id;
        self.regroup_find_usages(id, None, cx);
    }

    fn set_popup_usage_scope(&mut self, mut scope: Scope, cx: &mut Context<Self>) {
        let membership = self.usage_membership(&mut scope);
        let popup = self.popup.as_mut().unwrap();
        let session = popup.usages.as_mut().unwrap();
        session.model.query.scope = scope;
        session.membership = membership;
        session.model.shown = USAGE_PAGE;
        if results_available(&session.model.status) {
            update_rows(popup, None);
        }
        cx.notify();
    }

    pub(crate) fn popup_usage_scopes_changed(
        &mut self,
        renames: &[(String, String)],
        affected: &HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.popup.as_mut().and_then(|popup| popup.usages.as_mut()) else {
            return;
        };
        let mut last = Scope::Named(session.last_named_scope.clone());
        refresh_usage_scope(&mut last, &self.scopes, renames, affected);
        if let Scope::Named(last) = last {
            session.last_named_scope = last;
        }
        let scope = &mut session.model.query.scope;
        if refresh_usage_scope(scope, &self.scopes, renames, affected) {
            let scope = scope.clone();
            self.set_popup_usage_scope(scope, cx);
        }
    }

    fn accept_usages_popup_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let popup = self.popup.as_mut().unwrap();
        let session = popup.usages.as_mut().unwrap();
        match session.rows[row] {
            PopupRow::More(_) => {
                session.model.shown += USAGE_PAGE;
                update_rows(popup, Some(row));
                cx.notify();
            }
            PopupRow::Usage { file, occurrence } => {
                let file = &session.model.files[file];
                let usage = &file.usages[occurrence];
                let path = file.path.to_path_buf();
                let range = usage.range.clone();
                let position = OccurrencePosition::Usage {
                    row: None,
                    stale: usage.usage_validity != UsageValidity::Current,
                };
                let matched = Arc::from(session.model.query.symbol.as_str());
                let matched = crate::state::find_usages::usage_expected_spelling(usage, matched);
                self.close_popup(window, cx);
                self.open_occurrence(path, range, position, matched, window, cx);
            }
        }
    }

    pub(crate) fn usages_popup_row(
        &self,
        session: &Session,
        row: usize,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = &a.theme.color;
        let s = &a.scales;
        let selected = self.popup.as_ref().unwrap().state.selected == Some(row);
        let el = div()
            .id(("usages-popup-row", row))
            .debug_selector(move || format!("usages-popup-row-{row}"))
            .h(length(s.metric.picker_row_height))
            .w_full()
            .px(length(s.metric.menu_row_padding_x))
            .flex()
            .items_center()
            .gap(length(s.space.step_2))
            .rounded(length(s.radius.sm))
            .cursor_pointer()
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.accept_usages_popup_row(row, window, cx);
            }));
        match session.rows[row] {
            PopupRow::More(remaining) => el.child(format!("Show {remaining} more")),
            PopupRow::Usage { file, occurrence } => {
                let file = &session.model.files[file];
                let usage = &file.usages[occurrence];
                let (badge, ink) = match usage.kind {
                    Some(UsageKind::Read) => ("R", c.usage_read),
                    Some(UsageKind::Write) => ("W", c.usage_write),
                    Some(UsageKind::Import) => ("I", c.usage_import),
                    None => (
                        crate::state::find_results::GroupKind::OTHER_LABEL,
                        c.text_muted,
                    ),
                };
                el.child(
                    div()
                        .min_w(length(s.metric.icon_sm))
                        .flex_shrink_0()
                        .text_color(color(ink))
                        .child(badge),
                )
                .when(usage.usage_validity != UsageValidity::Current, |el| {
                    el.child(
                        div()
                            .flex_shrink_0()
                            .text_color(color(c.text_muted))
                            .child("Stale"),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w(length(s.space.step_0))
                        .truncate()
                        .child(result_label(
                            &usage.preview,
                            Some(usage.preview_match.clone()),
                            false,
                            a,
                        )),
                )
                .child(
                    div()
                        .max_w(length(s.metric.find_window_tab_max_width))
                        .truncate()
                        .text_color(color(c.text_secondary))
                        .child(format!("{}:{}", file.label, usage.line + 1)),
                )
            }
        }
        .into_any_element()
    }

    pub(crate) fn render_usages_popup(
        &self,
        popup: &crate::popup::Session,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let session = popup.usages.as_ref()?;
        if self.documents.active()?.key() != Some(&session.model.query.origin) {
            return None;
        }
        let (anchor, area) = match session.lens_anchor {
            Some(anchor) => (anchor, self.hover_editor_area()?),
            None => self.caret_anchor_rect(session.model.query.byte, window, cx)?,
        };
        let s = &a.scales;
        let c = &a.theme.color;
        let gap = s.metric.anchored_gap;
        let margin = s.space.step_2;
        let ring = a.theme.shadow.popover.ring.width;
        let available = room(anchor, area, Side::Above, gap, margin).max(room(
            anchor,
            area,
            Side::Below,
            gap,
            margin,
        ));
        let row_height = s.metric.picker_row_height;
        let header_height = s.metric.picker_input_height;
        let footer = match (session.model.incomplete, session.model.capped) {
            (true, true) => Some("Result limit reached. Server still analysing."),
            (true, false) => Some("Server still analysing. Results may be incomplete."),
            (false, true) => Some("Result limit reached"),
            (false, false) => None,
        };
        let message = if matches!(session.model.status, PopupStatus::Loading)
            && self.lsp_status.has_progress()
        {
            Some("Analysing…")
        } else {
            session.model.status.message()
        };
        let footer_height = if footer.is_some() { row_height } else { 0. };
        let max_rows = ((available - header_height - footer_height - 2. * ring) / row_height)
            .floor()
            .clamp(1., s.metric.picker_max_rows);
        let count = session.rows.len();
        let panel = div()
            .id("usages-popup")
            .debug_selector(|| "usages-popup".into())
            .w(length(
                s.metric.usages_popup_width.min(area.width - margin * 2.),
            ))
            .rounded(length(s.radius.md))
            .bg(color(c.surface_overlay))
            .text_color(color(c.text_primary))
            .shadow(shadow(a.theme.shadow.popover))
            .border(length(ring))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_popup(window, cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(length(header_height))
                    .px(length(s.metric.menu_row_padding_x))
                    .flex()
                    .items_center()
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_default))
                    .gap(length(s.space.step_2))
                    .child(
                        div()
                            .flex_1()
                            .min_w(length(s.space.step_0))
                            .truncate()
                            .child(session.model.query.symbol.clone()),
                    )
                    .child({
                        let label = session.model.query.scope.label().to_owned();
                        div()
                            .debug_selector({
                                let label = label.clone();
                                move || format!("usages-scope-{label}")
                            })
                            .flex_shrink_0()
                            .max_w(length(s.metric.breadcrumbs_crumb_max_width))
                            .truncate()
                            .text_color(color(c.text_secondary))
                            .border(length(s.border.hairline))
                            .border_color(color(c.border_default))
                            .rounded(length(s.radius.sm))
                            .px(length(s.space.step_2))
                            .child(label)
                    })
                    .when(results_available(&session.model.status), |el| {
                        el.child(
                            div()
                                .id("usages-open-find")
                                .debug_selector(|| "usages-open-find".into())
                                .flex_shrink_0()
                                .cursor_pointer()
                                .text_color(color(c.picker_match))
                                .child("Open in Find Window")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.handoff_popup_usages(window, cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .h(length((count.max(1) as f32).min(max_rows) * row_height))
                    .overflow_hidden()
                    .when_some(message, |el, message| {
                        el.flex()
                            .items_center()
                            .px(length(s.metric.menu_row_padding_x))
                            .text_color(color(c.text_muted))
                            .child({
                                let label = message.to_owned();
                                div()
                                    .debug_selector({
                                        let label = label.clone();
                                        move || label.clone()
                                    })
                                    .child(label)
                            })
                    })
                    .when(count > 0, |el| {
                        el.child(
                            uniform_list(
                                "usages-list",
                                count,
                                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                    let a = cx.global::<ThemeAdapter>();
                                    range.map(|row| this.popup_row(row, a, cx)).collect()
                                }),
                            )
                            .size_full()
                            .track_scroll(&popup.scroll),
                        )
                    }),
            )
            .when_some(footer, |el, footer| {
                el.child(
                    div()
                        .h(length(footer_height))
                        .px(length(s.metric.menu_row_padding_x))
                        .flex()
                        .items_center()
                        .text_color(color(c.text_muted))
                        .child(div().debug_selector(move || footer.into()).child(footer)),
                )
            });
        Some(
            AnchoredLayer {
                anchor,
                area,
                prefer: Side::Below,
                gap,
                margin,
                bounds: session.bounds.clone(),
                child: panel.into_any_element(),
            }
            .into_any_element(),
        )
    }
}

pub(crate) fn update_rows(popup: &mut crate::popup::Session, selected: Option<usize>) {
    let session = popup.usages.as_mut().unwrap();
    session.rows = popup_rows(&session.model, session.membership.as_ref());
    session.model.status = if session.rows.is_empty() {
        PopupStatus::Empty
    } else {
        PopupStatus::Ready
    };
    popup.state.set_items(
        session
            .rows
            .iter()
            .map(|_| Item {
                text: String::new(),
                enabled: true,
            })
            .collect(),
    );
    if let Some(row) = selected {
        popup.state.select(row);
    }
    if let Some(row) = popup.state.selected {
        popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
    }
}

fn results_available(status: &PopupStatus) -> bool {
    matches!(status, PopupStatus::Ready | PopupStatus::Empty)
}
