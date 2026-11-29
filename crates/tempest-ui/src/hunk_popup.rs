use std::{
    cell::Cell,
    error::Error,
    fmt,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{Context, Div, Hsla, KeyDownEvent, MouseButton, Stateful, Window, div, prelude::*};
use tempest_diff::{FileDiff, Hunk, LineKind};
use tempest_git::{DiffTarget, GitError, Repository, Revision, RollbackError};
use tempest_text::Buffer;

use crate::{
    actions,
    anchored::AnchoredLayer,
    editor::changes::MarkerPress,
    foundation::Foundation,
    local_history_vcs::{expect_git_write, tag_git_revision},
    state::{
        actions::{ActionContext, ActionId},
        anchored::Side,
        dialog::{Button, Choice, Dialog, Kind},
        documents::DocumentId,
        git::Repo,
        git_markers::{Marker, normalize_crlf},
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Stage,
    Rollback,
}

impl Operation {
    fn title(self) -> &'static str {
        match self {
            Self::Stage => "Stage Hunk",
            Self::Rollback => "Rollback Hunk",
        }
    }

    fn target(self) -> DiffTarget {
        match self {
            Self::Stage => DiffTarget::WorktreeVsIndex,
            Self::Rollback => DiffTarget::WorktreeVsHead,
        }
    }
}

pub(crate) struct WriteRequest {
    pub(crate) document: DocumentId,
    version: u64,
    path: PathBuf,
    relative: PathBuf,
    marker: Marker,
    hunk: Hunk,
    operation: Operation,
}

impl WriteRequest {
    pub(crate) fn matches(&self, doc: &crate::state::documents::Document) -> bool {
        doc.id == self.document && doc.version == self.version && doc.path == self.path
    }
}

#[derive(Debug)]
enum WriteError {
    Moved,
    Git(GitError),
    Rollback(RollbackError),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Moved
            | Self::Git(GitError::StalePatch)
            | Self::Rollback(RollbackError::Git(GitError::StalePatch)) => {
                f.write_str("Changes moved — reopen")
            }
            Self::Git(error) => error.fmt(f),
            Self::Rollback(error) => error.fmt(f),
        }
    }
}

impl Error for WriteError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Moved => None,
            Self::Git(error) => Some(error),
            Self::Rollback(error) => Some(error),
        }
    }
}

pub(crate) struct Preview {
    pub(crate) hunk: Hunk,
    marker: Marker,
    pub(crate) stage: bool,
    pub(crate) rollback: bool,
    pub(crate) reason: Option<&'static str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Previous,
    Next,
    Rollback,
    Stage,
    ShowDiff,
}

pub(crate) struct HunkPopup {
    pub(crate) press: MarkerPress,
    version: u64,
    read_generation: crate::state::git::Token,
    pub(crate) previews: Vec<Preview>,
    pub(crate) selected: usize,
    focus: Option<Control>,
    pub(crate) bounds: Rc<Cell<Rect>>,
}

impl HunkPopup {
    fn controls(&self) -> Vec<Control> {
        let mut controls = Vec::new();
        if self.selected > 0 {
            controls.push(Control::Previous);
        }
        if self.selected + 1 < self.previews.len() {
            controls.push(Control::Next);
        }
        if let Some(preview) = self.previews.get(self.selected) {
            if preview.rollback {
                controls.push(Control::Rollback);
            }
            controls.push(Control::ShowDiff);
            if preview.stage {
                controls.push(Control::Stage);
            }
        }
        controls
    }
}

fn default_control(controls: &[Control]) -> Option<Control> {
    controls
        .iter()
        .rev()
        .copied()
        .find(|&control| control != Control::ShowDiff)
        .or_else(|| controls.last().copied())
}

pub(crate) fn hunk_rows(hunk: &Hunk) -> Range<usize> {
    let start = hunk.new_start as usize - usize::from(hunk.new_lines != 0);
    start..start + hunk.new_lines as usize
}

fn same_lines(left: &Hunk, right: &Hunk) -> bool {
    left.lines.len() == right.lines.len()
        && left.lines.iter().zip(&right.lines).all(|(left, right)| {
            left.kind == right.kind
                && left.no_newline == right.no_newline
                && normalize_crlf(&left.content) == normalize_crlf(&right.content)
        })
}

fn unique_hunk(hunks: &[Hunk], marker: &Marker) -> Option<usize> {
    let mut matches = hunks
        .iter()
        .enumerate()
        .filter(|(_, hunk)| marker.touches_hunk(&hunk_rows(hunk)));
    let (index, _) = matches.next()?;
    matches.next().is_none().then_some(index)
}

fn preview_hunks(
    repo: &Repository,
    path: &Path,
    buffer: &Buffer,
    markers: &[Marker],
) -> Result<Vec<Preview>, GitError> {
    let head = repo.read_blob(Revision::Head, path)?;
    let index = repo.read_blob(Revision::Index, path)?;
    let head = head.as_deref().map(normalize_crlf);
    let index = index.as_deref().map(normalize_crlf);
    let buffer = buffer.to_string();
    let buf = buffer.as_bytes();
    let rollbacks = repo.diff_buffers(head.as_deref().unwrap_or_default(), buf)?;
    let stages = if head == index {
        rollbacks.clone()
    } else {
        index
            .as_ref()
            .map(|index| repo.diff_buffers(index, buf))
            .transpose()?
            .unwrap_or_default()
    };
    let mixed = head != index && index.as_ref().is_some_and(|index| index.as_ref() != buf);
    let mut previews: Vec<Preview> = Vec::new();
    for marker in markers {
        let rollback = unique_hunk(&rollbacks, marker).map(|index| &rollbacks[index]);
        let stage = unique_hunk(&stages, marker).map(|index| &stages[index]);
        let preferred = if marker.staged {
            rollback.or(stage)
        } else {
            stage.or(rollback)
        };
        let Some(hunk) = preferred else { continue };
        if previews.iter().any(|previous| previous.hunk == *hunk) {
            continue;
        }
        let can_stage = !marker.staged && stage.is_some_and(|stage| same_lines(stage, hunk));
        let can_rollback = !mixed
            && head.is_some()
            && index.is_some()
            && rollback.is_some_and(|rollback| same_lines(rollback, hunk));
        previews.push(Preview {
            hunk: hunk.clone(),
            marker: marker.clone(),
            stage: can_stage,
            rollback: can_rollback,
            reason: if head.is_none() && !can_stage {
                Some("Hunk rollback is unavailable for a new file.")
            } else if mixed {
                Some("Rollback unavailable because staged and unstaged changes differ.")
            } else if marker.staged {
                Some("This change is already staged.")
            } else {
                None
            },
        });
    }
    Ok(previews)
}

fn fresh_hunk(repo: &Repository, request: &WriteRequest) -> Result<(FileDiff, usize), WriteError> {
    if repo
        .has_content_filter(&request.relative)
        .map_err(WriteError::Git)?
    {
        return Err(WriteError::Moved);
    }
    let files = repo
        .diff(request.operation.target(), Some(&request.relative))
        .map_err(WriteError::Git)?;
    let mut files = files.into_iter().filter(|file| {
        file.new_path.as_deref() == Some(request.relative.as_os_str().as_encoded_bytes())
    });
    let file = files.next().ok_or(WriteError::Moved)?;
    if files.next().is_some() {
        return Err(WriteError::Moved);
    }
    let index = unique_hunk(&file.hunks, &request.marker).ok_or(WriteError::Moved)?;
    if hunk_rows(&file.hunks[index]) != hunk_rows(&request.hunk)
        || !same_lines(&file.hunks[index], &request.hunk)
    {
        return Err(WriteError::Moved);
    }
    Ok((file, index))
}

fn represented_rows(doc: &crate::state::documents::Document, row: usize) -> Range<usize> {
    let map = doc.folds.map();
    let end = doc
        .folds
        .header(row)
        .map_or(row + 1, |_| map.to_buffer(map.to_display(row) + 1));
    row..end
}

impl Foundation {
    fn change_at_caret(&self) -> Option<usize> {
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let byte = doc.selections.selections.first()?.head;
        let row = buffer.byte_to_line(byte);
        doc.changes
            .hidden_in(represented_rows(doc, row))
            .next()
            .map(|_| row)
    }

    pub(crate) fn hunk_action_context(&self, context: &mut ActionContext) {
        context.git_repo = matches!(self.git.state.repo, Repo::Ready(_));
        context.git_change_at_caret = self.change_at_caret().is_some();
        if self.hunk_popup.is_some() {
            context.editor_focused = false;
        }
    }

    pub(crate) fn show_change_at_row(
        &mut self,
        row: usize,
        focus: Option<Operation>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(doc) = self.documents.active() else {
            return false;
        };
        let Some(buffer) = doc.buffer.as_ref() else {
            return false;
        };
        let represented_rows = represented_rows(doc, row);
        let Some(marker) = doc
            .changes
            .hidden_in(represented_rows.clone())
            .next()
            .cloned()
        else {
            return false;
        };
        let Some((anchor, _)) = self.caret_anchor_rect(buffer.line_to_byte(row), window, cx) else {
            return false;
        };
        self.open_hunk_popup(
            MarkerPress {
                document: doc.id,
                row,
                marker,
                represented_rows,
                anchor: gpui::Bounds::new(
                    gpui::point(length(anchor.x), length(anchor.y)),
                    gpui::size(length(anchor.width), length(anchor.height)),
                ),
            },
            focus,
            cx,
        );
        true
    }

    fn show_change_at_caret(
        &mut self,
        focus: Option<Operation>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_command(cx);
        self.commit_composition();
        if let Some(row) = self.change_at_caret() {
            self.show_change_at_row(row, focus, window, cx);
        }
    }

    pub(crate) fn sync_hunk_popup(&mut self, cx: &mut Context<Self>) {
        if let Some(press) = self.git.marker_press.take() {
            self.open_hunk_popup(press, None, cx);
        }
        if self.hunk_popup.as_ref().is_some_and(|popup| {
            self.git.session.is_none()
                || !self.git.state.accept(popup.read_generation)
                || self.popup.is_some()
                || self.menu.is_some()
                || self.documents.active().is_none_or(|doc| {
                    doc.id != popup.press.document || doc.version != popup.version
                })
        }) {
            self.close_hunk_popup(cx);
        }
    }

    fn close_hunk_popup(&mut self, cx: &mut Context<Self>) {
        self.hunk_popup = None;
        self.git.marker_selection = None;
        cx.notify();
    }

    fn open_hunk_popup(
        &mut self,
        press: MarkerPress,
        focus: Option<Operation>,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.id == press.document)
        else {
            return;
        };
        let (Some(relative), Some(buffer)) = (doc.changes.path.clone(), doc.buffer.as_ref()) else {
            return;
        };
        let buffer = buffer.snapshot();
        let mut markers: Vec<_> = doc
            .changes
            .hidden_in(press.represented_rows.clone())
            .cloned()
            .collect();
        if let Some(at) = markers.iter().position(|marker| marker == &press.marker) {
            markers.swap(0, at);
        }
        let bounds = Rc::new(Cell::new(Rect::default()));
        self.git.marker_selection = None;
        self.hunk_popup = Some(HunkPopup {
            press,
            version: doc.version,
            read_generation: self.git.state.begin_read(),
            previews: Vec::new(),
            selected: 0,
            focus: None,
            bounds: bounds.clone(),
        });
        self.diagnostic_hover.hide();
        self.tooltips.hide_on_input();
        self.git_read(
            move |repo| preview_hunks(repo, &relative, &buffer, &markers),
            move |this, result, cx| {
                let Some(popup) = this
                    .hunk_popup
                    .as_mut()
                    .filter(|popup| Rc::ptr_eq(&popup.bounds, &bounds))
                else {
                    return;
                };
                match result {
                    Ok(previews) if !previews.is_empty() => {
                        popup.previews = previews;
                        let preferred = focus.map(|operation| match operation {
                            Operation::Stage => Control::Stage,
                            Operation::Rollback => Control::Rollback,
                        });
                        let controls = popup.controls();
                        popup.focus = preferred
                            .filter(|control| controls.contains(control))
                            .or_else(|| default_control(&controls));
                        this.update_hunk_outline();
                        cx.notify();
                    }
                    Ok(_) => this.hunk_notice(
                        "Could not show change",
                        "Changes moved — reopen".into(),
                        cx,
                    ),
                    Err(error) => this.hunk_notice("Could not show change", error.to_string(), cx),
                }
            },
            cx,
        );
        cx.notify();
    }

    fn update_hunk_outline(&mut self) {
        self.git.marker_selection = self.hunk_popup.as_ref().and_then(|popup| {
            Some((
                popup.press.document,
                hunk_rows(&popup.previews.get(popup.selected)?.hunk),
            ))
        });
    }

    fn hunk_notice(&mut self, title: &str, body: String, cx: &mut Context<Self>) {
        self.close_hunk_popup(cx);
        self.replace_dialog(Some(Dialog::notice(title.into(), body)));
        cx.notify();
    }

    pub(crate) fn hunk_popup_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let modifiers = event.keystroke.modifiers;
        if self.hunk_popup.is_none() || modifiers.platform || modifiers.control || modifiers.alt {
            return false;
        }
        let key = event.keystroke.key.as_str();
        if !matches!(key, "escape" | "tab" | "enter") {
            return false;
        }
        if self.composition().is_some() {
            if key == "escape" {
                self.clear_composition();
            } else {
                self.commit_composition();
            }
            self.reset_caret(cx);
            return true;
        }
        match key {
            "escape" => self.close_hunk_popup(cx),
            "tab" => {
                let popup = self.hunk_popup.as_mut().unwrap();
                let controls = popup.controls();
                if !controls.is_empty() {
                    let current = popup
                        .focus
                        .and_then(|focus| controls.iter().position(|control| *control == focus));
                    let step = if modifiers.shift {
                        controls.len() - 1
                    } else {
                        1
                    };
                    popup.focus =
                        Some(controls[current.map_or(0, |index| (index + step) % controls.len())]);
                    cx.notify();
                }
            }
            "enter" => {
                if let Some(control) = self.hunk_popup.as_ref().and_then(|popup| popup.focus) {
                    self.use_hunk_control(control, cx);
                }
            }
            _ => unreachable!(),
        }
        true
    }

    fn use_hunk_control(&mut self, control: Control, cx: &mut Context<Self>) {
        let Some(popup) = self
            .hunk_popup
            .as_mut()
            .filter(|popup| popup.controls().contains(&control))
        else {
            return;
        };
        match control {
            Control::Previous | Control::Next => {
                if control == Control::Previous {
                    popup.selected -= 1;
                } else {
                    popup.selected += 1;
                }
                popup.focus = default_control(&popup.controls());
                self.update_hunk_outline();
                cx.notify();
            }
            Control::Stage => self.submit_hunk(Operation::Stage, cx),
            Control::ShowDiff => {
                self.close_hunk_popup(cx);
                self.show_active_diff(cx);
            }
            Control::Rollback => {
                let document = popup.press.document;
                let path = self.documents.get(document).map(|doc| doc.name());
                self.replace_dialog(Some(Dialog {
                    kind: Kind::Standard, busy: false, close_after_save: false,
                    glyph: "icons/info.svg", title: "Rollback this hunk?".into(), path,
                    body: "The displayed changes will be reverted. The current file will be saved in Local History.".into(),
                    buttons: vec![
                        Button { choice: Choice::Cancel, title: "Cancel", primary: false },
                        Button { choice: Choice::Rollback, title: "Rollback Hunk", primary: true },
                    ],
                    focused: 0,
                    document: Some(document),
                }));
                cx.notify();
            }
        }
    }

    pub(crate) fn respond_hunk_dialog(&mut self, choice: Choice, cx: &mut Context<Self>) -> bool {
        if !self.dialog.as_ref().is_some_and(|dialog| {
            dialog
                .buttons
                .iter()
                .any(|button| button.choice == Choice::Rollback)
        }) {
            return false;
        }
        self.replace_dialog(None);
        if choice == Choice::Rollback {
            self.submit_hunk(Operation::Rollback, cx);
        } else {
            self.close_hunk_popup(cx);
        }
        true
    }

    fn submit_hunk(&mut self, operation: Operation, cx: &mut Context<Self>) {
        let Some(popup) = self.hunk_popup.take() else {
            return;
        };
        self.git.marker_selection = None;
        let Some(preview) = popup.previews.into_iter().nth(popup.selected) else {
            return;
        };
        if !(match operation {
            Operation::Stage => preview.stage,
            Operation::Rollback => preview.rollback,
        }) {
            return;
        }
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.id == popup.press.document && doc.version == popup.version)
        else {
            self.hunk_notice(
                "Could not apply change",
                "Changes moved — reopen".into(),
                cx,
            );
            return;
        };
        let Some(relative) = doc.changes.path.clone() else {
            return;
        };
        let request = WriteRequest {
            document: doc.id,
            version: doc.version,
            path: doc.path.clone(),
            relative,
            marker: preview.marker,
            hunk: preview.hunk,
            operation,
        };
        if doc.dirty {
            if !self.start_hunk_save(request, cx) {
                self.hunk_notice(
                    "Could not save file",
                    "Wait for the current file operation and reopen the change.".into(),
                    cx,
                );
            }
        } else {
            self.finish_hunk_save(request, true, cx);
        }
    }

    pub(crate) fn finish_hunk_save(
        &mut self,
        request: WriteRequest,
        clean: bool,
        cx: &mut Context<Self>,
    ) {
        let current = |view: &Self, id, version, path: &Path| {
            view.documents
                .get(id)
                .is_some_and(|doc| !doc.dirty && doc.version == version && doc.path == path)
        };
        if !clean || !current(self, request.document, request.version, &request.path) {
            self.hunk_notice(
                "Could not apply change",
                "Changes moved — reopen".into(),
                cx,
            );
            return;
        }
        let Some(session) = self
            .git
            .session
            .as_ref()
            .filter(|session| session.repo.worktree().join(&request.relative) == request.path)
        else {
            return;
        };
        let history = session.history.clone();
        let recorder = self.history_recorder();
        let (id, version, path, operation) = (
            request.document,
            request.version,
            request.path.clone(),
            request.operation,
        );
        let sent = self.git_write(operation.title(), false, move |repo, _, _| {
            let (file, hunk) = fresh_hunk(repo, &request)?;
            match operation {
                Operation::Stage => repo.stage_hunk(&file, hunk).map_err(WriteError::Git),
                Operation::Rollback => {
                    let rolled_back = repo
                        .rollback_hunks_with_publication(&history, &file, &[hunk], |path, bytes| {
                            expect_git_write(recorder.as_ref(), path, bytes)
                        })
                        .map_err(WriteError::Rollback)?;
                    if let Some(snapshot) = rolled_back.snapshot {
                        tag_git_revision(recorder.as_ref(), &request.path, "Rollback Change", snapshot);
                    }
                    Ok(())
                }
            }
        }, move |this, result, cx| {
            match result {
                Err(error) => {
                    let body = this.git.state.result_line.clone().unwrap_or_else(|| error.to_string());
                    this.hunk_notice(operation.title(), body, cx);
                }
                Ok(()) if operation == Operation::Rollback => {
                    if current(this, id, version, &path) {
                        this.reload_document(id, cx);
                    } else if this.documents.get(id).is_some() {
                        this.hunk_notice("Hunk rolled back on disk", "The buffer changed during rollback. Reload the file to see the rollback.".into(), cx);
                    }
                }
                Ok(()) => {}
            }
        });
        if !sent {
            self.hunk_notice(
                operation.title(),
                "Git is unavailable for this file.".into(),
                cx,
            );
        }
    }

    pub(crate) fn render_hunk_popup(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnchoredLayer> {
        let popup = self.hunk_popup.as_ref().filter(|_| self.dialog.is_none())?;
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let (caret, area) =
            self.caret_anchor_rect(buffer.line_to_byte(popup.press.row), window, cx)?;
        let anchor = Rect {
            x: popup.press.anchor.origin.x.into(),
            width: popup.press.anchor.size.width.into(),
            ..caret
        };
        let s = &a.scales;
        let c = &a.theme.color;
        let mut panel = div()
            .id("hunk-popup")
            .debug_selector(|| "hunk-popup".into())
            .max_w_full()
            .w(length(s.metric.hovercard_max_width))
            .max_h(length(s.metric.hovercard_max_height))
            .overflow_y_scroll()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_hunk_popup(cx)))
            .bg(color(c.surface_overlay))
            .border(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .rounded(length(s.radius.md))
            .shadow(crate::theme_adapter::shadow(a.theme.shadow.popover))
            .p(length(s.space.step_2))
            .flex()
            .flex_col()
            .gap(length(s.space.step_2));
        if let Some(preview) = popup.previews.get(popup.selected) {
            let button =
                |id: &'static str, title: &'static str, enabled, control| {
                    div()
                        .id(id)
                        .debug_selector(move || id.into())
                        .px(length(s.space.step_2))
                        .py(length(s.space.step_1))
                        .rounded(length(s.radius.sm))
                        .border(length(s.border.hairline))
                        .border_color(color(if popup.focus == Some(control) {
                            c.focus_ring
                        } else {
                            c.border_subtle
                        }))
                        .text_color(color(if enabled {
                            c.text_primary
                        } else {
                            c.text_muted
                        }))
                        .child(title)
                        .when(enabled, |el| {
                            el.cursor_pointer()
                                .hover(|el| el.bg(color(c.fill_hover)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.use_hunk_control(control, cx)
                                }))
                        })
                };
            let limit = s.metric.hunk_popup_max_rows as usize;
            let lines = &preview.hunk.lines;
            let rows = div()
                .font_family(a.code_family())
                .text_size(length(s.typography.code_sm.size))
                .line_height(length(s.typography.code_sm.line))
                .children(lines.iter().take(limit).map(|line| {
                    let (prefix, fill): (_, Option<Hsla>) = match line.kind {
                        LineKind::Context => ("  ", None),
                        LineKind::Removed => ("− ", Some(color(c.diff_removed_background))),
                        LineKind::Added => ("+ ", Some(color(c.diff_added_background))),
                    };
                    let text = String::from_utf8_lossy(&line.content);
                    div()
                        .w_full()
                        .px(length(s.space.step_1))
                        .text_ellipsis()
                        .when_some(fill, |el, fill| el.bg(fill))
                        .child(format!("{prefix}{}", text.trim_end_matches(['\r', '\n'])))
                }));
            panel = panel
                .when(popup.previews.len() > 1, |panel| {
                    panel.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(button(
                                "hunk-previous",
                                "Previous",
                                popup.selected > 0,
                                Control::Previous,
                            ))
                            .child(format!(
                                "Change {} of {}",
                                popup.selected + 1,
                                popup.previews.len()
                            ))
                            .child(button(
                                "hunk-next",
                                "Next",
                                popup.selected + 1 < popup.previews.len(),
                                Control::Next,
                            )),
                    )
                })
                .child(rows)
                .when(lines.len() > limit, |panel| {
                    panel.child(format!("… {} more lines", lines.len() - limit))
                })
                .when_some(preview.reason, |panel, reason| {
                    panel.child(div().text_color(color(c.text_secondary)).child(reason))
                })
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(length(s.space.step_2))
                        .child(button(
                            "hunk-rollback",
                            "Rollback Hunk",
                            preview.rollback,
                            Control::Rollback,
                        ))
                        .child(button(
                            "hunk-show-diff",
                            "Show Diff",
                            true,
                            Control::ShowDiff,
                        ))
                        .child(button(
                            "hunk-stage",
                            "Stage Hunk",
                            preview.stage,
                            Control::Stage,
                        )),
                );
        } else {
            panel = panel.child("Loading change…");
        }
        Some(AnchoredLayer {
            anchor,
            area,
            prefer: Side::Below,
            gap: s.space.step_1,
            margin: s.space.step_2,
            bounds: popup.bounds.clone(),
            child: panel.into_any_element(),
        })
    }
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element.when(
        ActionId::ShowChangeAtCaret.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::ShowChangeAtCaret, window, cx| {
                    this.show_change_at_caret(None, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &actions::StageHunk, window, cx| {
                this.show_change_at_caret(Some(Operation::Stage), window, cx)
            }))
            .on_action(cx.listener(|this, _: &actions::RollbackHunk, window, cx| {
                this.show_change_at_caret(Some(Operation::Rollback), window, cx)
            }))
        },
    )
}
