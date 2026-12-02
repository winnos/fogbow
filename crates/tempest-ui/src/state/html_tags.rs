//! A tag edit shares snippet range tracking and painting, with one real caret.
use std::{ops::Range, time::Duration};

use tempest_syntax::{LanguageConfig, SyntaxState, html_tags};
use tempest_text::{
    AppliedTransaction, Change, EditKind, Selection, SelectionSet, Transaction, UndoGroupToken,
};

use super::{
    documents::{Document, DocumentEdit},
    snippet::{EditOrigin, SnippetSession},
};

pub(crate) struct TagEdit {
    linked: SnippetSession,
    version: u64,
    undo: Option<UndoGroupToken>,
    ended: bool,
}

impl TagEdit {
    fn contains(&self, selection: &Range<usize>) -> bool {
        contains(&self.linked.stops[0][0], selection)
    }
}

fn contains(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

impl Document {
    fn html_tag_language(&self) -> Option<&'static LanguageConfig> {
        if !self.mode.language_features_enabled()
            || !self.valid_utf8
            || self.read_only_reason.is_some()
            || self.snippet.is_some()
            || self
                .views
                .extras
                .column
                .block_for(&self.selections)
                .is_some()
        {
            return None;
        }
        tempest_syntax::language_for_path(&self.path).filter(|language| language.id == "html")
    }

    pub(crate) fn html_tag_typed(&self, text: &str, tx: Transaction) -> Option<Transaction> {
        let [before] = tx.selections_before.selections.as_slice() else {
            return None;
        };
        let [change] = tx.changes.as_slice() else {
            return None;
        };
        if !before.is_empty() || change.range != before.range() || change.text() != text {
            return None;
        }
        let query = match text {
            ">" => html_tags::after_opening_tag,
            "/" if before.head > 0
                && self
                    .buffer
                    .as_ref()?
                    .slice(before.head - 1..before.head)
                    .ok()?
                    .to_string()
                    == "<" =>
            {
                html_tags::after_closing_slash
            }
            _ => return None,
        };
        let language = self.html_tag_language()?;
        let mut preview = self.buffer.as_ref()?.snapshot();
        let mut selections = self.selections.clone();
        let record = tx.apply(&mut preview, &mut selections).ok()?;
        let caret = selections.selections[0].head;
        let suffix = if let Some(tree) = self.syntax.tree(self.version) {
            let tree = tree
                .clone()
                .reparse_after_edits(language, &preview, &[record])
                .ok()?;
            query(&tree, &preview, caret)
        } else {
            let nearby = (text == ">" && preview.len_bytes() > html_tags::TAG_WINDOW_BYTES)
                .then(|| {
                    let (context, edits) = self.syntax.edited_tree(&record)?;
                    html_tags::after_opening_tag_near(
                        &context,
                        &preview,
                        caret,
                        &edits,
                        html_tags::TAG_WINDOW_BYTES,
                    )
                })
                .flatten();
            match nearby {
                Some(close) => close,
                None => {
                    let tree = SyntaxState::new(language, &preview).ok()?.snapshot();
                    query(&tree, &preview, caret)
                }
            }
        }?;
        let caret = if text == "/" {
            caret + suffix.len()
        } else {
            caret
        };
        Some(Transaction::new(
            vec![Change::new(change.range.clone(), format!("{text}{suffix}"))],
            tx.selections_before,
            SelectionSet::caret(caret),
        ))
    }

    fn tag_edit_at_selection(&self) -> Option<&TagEdit> {
        let session = self.tag_edit.as_ref()?;
        let [selection] = self.selections.selections.as_slice() else {
            return None;
        };
        (session.version == self.version
            && self.html_tag_language().is_some()
            && session.contains(&selection.range()))
        .then_some(session)
    }

    pub(crate) fn tag_mirror(&self) -> Option<&SnippetSession> {
        self.tag_edit_at_selection()
            .filter(|session| !session.ended)
            .map(|session| &session.linked)
    }

    pub(crate) fn sync_tag_edit(&mut self) {
        if self.tag_edit.is_some() && self.tag_edit_at_selection().is_none() {
            self.tag_edit = None;
        }
    }

    pub(crate) fn end_tag_edit(&mut self) {
        if let Some(session) = &mut self.tag_edit {
            // Local suppression allows ordinary editing after Escape or Tab.
            session.ended = true;
        }
    }

    pub(crate) fn begin_tag_edit(&mut self, range: &Range<usize>) {
        self.sync_tag_edit();
        if self.tag_edit.is_some() {
            return;
        }
        let Some(linked) = self.tag_mirror_for(range) else {
            return;
        };
        self.tag_edit = Some(TagEdit {
            linked,
            version: self.version,
            undo: None,
            ended: false,
        });
    }

    fn tag_mirror_for(&self, range: &Range<usize>) -> Option<SnippetSession> {
        let language = self.html_tag_language()?;
        let buffer = self.buffer.as_ref()?;
        let [selection] = self.selections.selections.as_slice() else {
            return None;
        };
        let selected = selection.range();
        let parsed;
        let tree = match self.syntax.tree(self.version) {
            Some(tree) => tree,
            None => {
                // Avoid a synchronous parse for ordinary content typing when
                // the published tree is still catching up.
                let prefix = selected.start.min(range.start);
                let row = buffer.byte_to_line(prefix);
                let text = buffer
                    .slice(buffer.line_to_byte(row)..prefix)
                    .ok()?
                    .to_string();
                let (_, tail) = text.rsplit_once('<')?;
                if !tail
                    .strip_prefix('/')
                    .unwrap_or(tail)
                    .chars()
                    .all(html_tags::is_name_char)
                {
                    return None;
                }
                parsed = match self.syntax.caught_up_tree(language, buffer) {
                    Some(tree) => tree,
                    None => SyntaxState::new(language, buffer).ok()?.snapshot(),
                };
                &parsed
            }
        };
        let [primary, partner] = html_tags::matching_names(tree, buffer, selected)?;
        if !contains(&primary, range) {
            return None;
        }
        // These carets seed the snippet range tracker only. The real selection
        // and its direction stay under the user's control.
        let carets = SelectionSet {
            selections: vec![*selection, Selection::caret(partner.start)],
        };
        SnippetSession::linked(vec![primary, partner], &carets)
    }

    pub(crate) fn apply_tag_edit(
        &mut self,
        tx: &Transaction,
        kind: EditKind,
        now: Duration,
    ) -> Result<Vec<AppliedTransaction>, String> {
        let [change] = tx.changes.as_slice() else {
            return self.apply(tx, kind, now);
        };
        if !change.text().chars().all(html_tags::is_name_char) {
            self.tag_edit = None;
            return self.apply(tx, kind, now);
        }
        self.begin_tag_edit(&change.range);
        let Some(mut session) = self.tag_edit.take() else {
            return self.apply(tx, kind, now);
        };
        let records = if session.ended {
            self.apply(tx, kind, now)?
        } else {
            let Some(linked) = session
                .linked
                .mirror_primary_change(self.buffer.as_ref().unwrap(), tx)
            else {
                return self.apply(tx, kind, now);
            };
            self.apply(
                DocumentEdit::Joined(&linked, &mut session.undo, None),
                kind,
                now,
            )?
        };
        if session.linked.edited(&records, EditOrigin::User) {
            session.version = self.version;
            self.tag_edit = Some(session);
            self.sync_tag_edit();
        }
        Ok(records)
    }
}
