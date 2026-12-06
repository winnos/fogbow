//! Formatting availability and startup for the explicit Python format paths.
use futures::future::{Either, select};
use gpui::{Context, Task};
use std::ops::Range;
use tempest_lsp::web::ServerKind;

use crate::{
    foundation::Foundation,
    state::{
        documents::{Document, DocumentId},
        quality_edit::{ComputedEdit, EditVersion, StepFailure},
    },
};

pub(crate) const UNAVAILABLE: &str = "Ruff is not running";
pub(crate) const NO_RANGE_FORMATTING: &str = "Ruff cannot format a selection";

impl Foundation {
    pub(crate) fn ruff_formatter_available(&self, doc: &Document) -> bool {
        if let Some((_, connection, _, _)) = self.web_document_server_for(doc.id, ServerKind::Ruff)
        {
            let selection = doc
                .selections
                .selections
                .iter()
                .any(|selection| !selection.is_empty());
            if selection {
                connection.capabilities.range_formatting
            } else {
                connection.capabilities.formatting
            }
        } else {
            // Power Save can leave a Python file with no session until an explicit request.
            doc.key().is_some() && self.ruff_can_start_for_formatting()
        }
    }

    pub(crate) fn python_format_edit(
        &mut self,
        id: DocumentId,
        selection: Option<Range<usize>>,
        include_cleanup: bool,
        version: EditVersion,
        cx: &mut Context<Self>,
    ) -> Task<Result<ComputedEdit, StepFailure>> {
        let Some(starting) = self.await_ruff_start_for_formatting(cx) else {
            return self.server_format_edit(id, selection, include_cleanup, cx);
        };
        let timeout = cx
            .background_executor()
            .timer(self.lsp_environment.request_timeout);
        cx.spawn(async move |this, cx| {
            match select(starting, timeout).await {
                Either::Left((Ok(()), _)) => (),
                Either::Left((Err(_), _)) => {
                    return Err(StepFailure::Unavailable(UNAVAILABLE.into()));
                }
                Either::Right(_) => {
                    return Err(StepFailure::Failed("Ruff startup timed out".into()));
                }
            }
            let task = this
                .update(cx, |this, cx| {
                    if !this.quality_edit_is_current(id, version)
                        || this.code_quality.is_shutting_down()
                    {
                        return Err(StepFailure::Stale);
                    }
                    Ok(this.server_format_edit(id, selection, include_cleanup, cx))
                })
                .unwrap_or(Err(StepFailure::Stale))?;
            task.await
        })
    }
}

#[cfg(test)]
#[path = "python_reformat_tests.rs"]
mod tests;
