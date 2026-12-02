use super::IntentionsPopup;
use gpui::{Context, Div, Stateful, Task, Window, prelude::*};
use tempest_format::StylelintDiagnostic;
use tempest_lsp::{lifecycle::Encoding, sync::Position};
use tempest_text::{Buffer, Change, LineEnding};

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        documents::DocumentId,
        intentions::StylelintAction,
        quality_edit::{ComputedEdit, StepFailure, changed_lines},
    },
    stylelint::FixTarget,
    theme_adapter::ThemeAdapter,
};

const FIX_FILE: &str = "Stylelint: Fix current file";

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element.when(
        ActionId::StylelintFixAll.spec().enabled(context, true),
        |el| {
            el.on_action(cx.listener(|this, _: &actions::StylelintFixAll, _, cx| {
                this.flush_pending_command(cx);
                if let Some(target) = this
                    .documents
                    .active
                    .and_then(|id| this.configured_stylelint_fix_target(id))
                {
                    this.start_stylelint_fix(target, cx);
                }
            }))
        },
    )
}

pub(crate) fn actions_at(
    buffer: &Buffer,
    caret: usize,
    diagnostics: &[StylelintDiagnostic],
) -> Vec<StylelintAction> {
    let line = buffer.byte_to_line(caret);
    let byte = |position: tempest_format::StylelintPosition| {
        Encoding::Utf16.byte(
            buffer,
            Position {
                line: position.line,
                character: position.column,
            },
        )
    };
    let crlfs: Vec<_> = if buffer.line_ending() == LineEnding::Crlf {
        (1..buffer.line_count())
            .map(|row| buffer.byte_to_utf16_offset(buffer.line_to_byte(row)) + row - 2)
            .collect()
    } else {
        Vec::new()
    };
    let offset = |unit| {
        let removed = crlfs.partition_point(|&cr| cr < unit);
        // A position inside CRLF has no boundary in the editor's LF buffer.
        if removed > 0 && crlfs[removed - 1] + 1 == unit {
            return None;
        }
        let unit = unit - removed;
        let byte = buffer.utf16_offset_to_byte(unit);
        (buffer.byte_to_utf16_offset(byte) == unit).then_some(byte)
    };
    let mut actions: Vec<_> = diagnostics
        .iter()
        .enumerate()
        .filter_map(|(index, row)| {
            let start = byte(row.start);
            let end = byte(row.end).saturating_sub(1).max(start);
            if !(buffer.byte_to_line(start)..=buffer.byte_to_line(end)).contains(&line) {
                return None;
            }
            let fix = row.fix.as_ref()?;
            let start = offset(fix.range[0])?;
            let end = offset(fix.range[1])?;
            if start > end {
                return None;
            }
            Some(StylelintAction {
                identity: format!("stylelint:{index}"),
                title: format!("Stylelint: Fix {}", row.rule.as_deref()?),
                change: Some(Change::new(start..end, &fix.text)),
            })
        })
        .collect();
    actions.push(StylelintAction {
        identity: "stylelint:file".into(),
        title: FIX_FILE.into(),
        change: None,
    });
    actions
}

impl Foundation {
    pub(crate) fn stylelint_action_context(&self, context: &mut ActionContext) {
        context.stylelint_active = self.documents.active.is_some_and(|id| {
            !self.saving_with_actions(id) && self.configured_stylelint_fix_target(id).is_some()
        });
    }

    fn stylelint_intention_actions(
        &mut self,
        target: FixTarget,
        caret: usize,
        cx: &mut Context<Self>,
    ) -> Option<Task<Result<Vec<StylelintAction>, StepFailure>>> {
        let buffer = self.documents.get(target.id)?.server_snapshot()?;
        let snapshot = buffer.snapshot();
        let text = cx
            .background_executor()
            .spawn(async move { snapshot.serialize() });
        let work = self.stylelint_work(
            target,
            text,
            |worker, path, text, send| {
                worker.inspect(path, text, move |result| {
                    let _ = send.send(result);
                });
            },
            cx,
        );
        let executor = cx.background_executor().clone();
        Some(cx.spawn(async move |_, _| {
            let rows = work.await?;
            Ok(executor
                .spawn(async move { actions_at(&buffer, caret, &rows) })
                .await)
        }))
    }

    pub(crate) fn stylelint_fix_edit(
        &mut self,
        id: DocumentId,
        cx: &mut Context<Self>,
    ) -> Task<Result<ComputedEdit, StepFailure>> {
        let Some(target) = self.stylelint_fix_target(id) else {
            return Task::ready(Err(StepFailure::NotApplicable(
                "Stylelint is unavailable for this file".into(),
            )));
        };
        self.stylelint_file_edit(target, cx)
    }

    fn stylelint_file_edit(
        &mut self,
        target: FixTarget,
        cx: &mut Context<Self>,
    ) -> Task<Result<ComputedEdit, StepFailure>> {
        let Some(buffer) = self
            .documents
            .get(target.id)
            .and_then(|doc| doc.server_snapshot())
        else {
            return Task::ready(Err(StepFailure::Stale));
        };
        let version = target.version;
        let snapshot = buffer.snapshot();
        let text = cx
            .background_executor()
            .spawn(async move { snapshot.serialize() });
        let work = self.stylelint_work(
            target,
            text,
            |worker, path, text, send| {
                worker.fix_cancellable(path, text, move |result| {
                    let _ = send.send(result);
                })
            },
            cx,
        );
        let executor = cx.background_executor().clone();
        cx.spawn(async move |_, _| {
            let code = work.await?;
            executor
                .spawn(async move {
                    let Some(code) = code else {
                        return Ok(ComputedEdit::new(version, Vec::new()));
                    };
                    let line_ending = code
                        .contains('\n')
                        .then(|| Buffer::new(&code).line_ending())
                        .filter(|&ending| ending != buffer.line_ending());
                    Ok(ComputedEdit {
                        version,
                        changes: changed_lines(&buffer, &code),
                        line_ending,
                    })
                })
                .await
        })
    }

    fn apply_stylelint_intention(
        &mut self,
        target: FixTarget,
        action: StylelintAction,
        cx: &mut Context<Self>,
    ) {
        if let Some(change) = action.change {
            let edit = ComputedEdit::new(target.version, vec![change]);
            self.apply_stylelint_fix(&target, Ok(edit), cx);
        } else {
            self.start_stylelint_fix(target, cx);
        }
    }

    fn start_stylelint_fix(&mut self, target: FixTarget, cx: &mut Context<Self>) {
        if self.saving_with_actions(target.id) || !self.stylelint_fix_is_current(&target) {
            return;
        }
        self.break_edit_run();
        self.flush_document_syntax(target.id, cx);
        let work = self.stylelint_file_edit(target.clone(), cx);
        cx.spawn(async move |this, cx| {
            let edit = work.await;
            let _ = this.update(cx, |this, cx| this.apply_stylelint_fix(&target, edit, cx));
        })
        .detach();
    }

    fn apply_stylelint_fix(
        &mut self,
        target: &FixTarget,
        edit: Result<ComputedEdit, StepFailure>,
        cx: &mut Context<Self>,
    ) {
        let result = edit.and_then(|edit| {
            if self.saving_with_actions(target.id) || !self.stylelint_fix_is_current(target) {
                return Err(StepFailure::Stale);
            }
            self.apply_quality_edit(target.id, edit, cx)
        });
        let message = match result {
            Ok(true) => return,
            Ok(false) => "No Stylelint fixes to apply".into(),
            Err(StepFailure::Stale) => "Stylelint fixes were not applied: the file changed".into(),
            Err(
                StepFailure::Unavailable(reason)
                | StepFailure::Failed(reason)
                | StepFailure::NotApplicable(reason),
            ) => reason,
        };
        self.quality_notice(message, cx);
    }

    pub(super) fn open_stylelint_intentions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(doc) = self.documents.active() else {
            return false;
        };
        let Some(target) = self.configured_stylelint_fix_target(doc.id) else {
            return false;
        };
        let Some(caret) = doc
            .selections
            .selections
            .first()
            .map(|selection| selection.head)
        else {
            return false;
        };
        let Some(work) = self.stylelint_intention_actions(target.clone(), caret, cx) else {
            return false;
        };
        self.close_completion();
        self.close_signature();
        let mut popup = IntentionsPopup::new(
            target.id,
            caret,
            cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize,
        );
        popup.window = Some(window.window_handle());
        popup.stylelint_target = Some(target.clone());
        popup.fetch = Some(cx.spawn(async move |this, cx| {
            let actions = work.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if this.ensure_current_intentions(cx)
                    && let Some(popup) = &mut this.intentions
                    && popup.stylelint_target.as_ref() == Some(&target)
                {
                    popup.fetch.take().unwrap().detach();
                    popup.list.replace_stylelint(actions, &popup.input.text());
                    popup.reveal_selection();
                    cx.notify();
                }
            });
        }));
        self.intentions = Some(popup);
        self.input.line_bounds = None;
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        true
    }

    pub(super) fn ensure_current_stylelint_intentions(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let target = self.intentions.as_ref()?.stylelint_target.as_ref()?;
        if self.stylelint_fix_is_current(target) {
            Some(true)
        } else {
            self.close_intentions(cx);
            Some(false)
        }
    }

    pub(super) fn accept_stylelint_intention(&mut self, cx: &mut Context<Self>) -> bool {
        let popup = self.intentions.as_ref().unwrap();
        let Some(action) = popup
            .list
            .selected()
            .and_then(|entry| entry.stylelint.clone())
        else {
            return false;
        };
        if let Some(target) = popup.stylelint_target.clone() {
            self.close_intentions(cx);
            self.apply_stylelint_intention(target, action, cx);
        }
        true
    }
}
