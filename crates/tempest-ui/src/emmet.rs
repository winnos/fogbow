//! Emmet uses the normal editor transaction and snippet navigation paths.
use std::ops::Range;

use gpui::{Context, Div, KeyDownEvent, Modifiers, Stateful, Window, prelude::*};
use tempest_emmet::{
    EmmetError, ErrorKind, Expansion, Options, Syntax, abbreviation_before, expand,
};
use tempest_syntax::{SyntaxState, emmet_context, language_for_path};
use tempest_text::{Buffer, Change, EditKind, SelectionSet, Transaction};

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        dialog::Dialog,
        documents::Document,
        settings::Settings,
        snippet::SnippetSession,
    },
};

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element.when(
        ActionId::ExpandEmmetAbbreviation
            .spec()
            .enabled(context, true),
        |element| {
            element.on_action(
                cx.listener(|this, _: &actions::ExpandEmmetAbbreviation, _, cx| {
                    this.expand_emmet_action(cx);
                }),
            )
        },
    )
}

impl Foundation {
    pub(crate) fn emmet_action_context(&self, context: &mut ActionContext) {
        context.emmet_document =
            self.settings.emmet_enabled && self.documents.active().and_then(emmet_syntax).is_some();
    }

    pub(crate) fn emmet_composing_tab(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Indent is disabled while marked text is active. Consume the native
        // key before it can reach the input handler as replacement text.
        if event.keystroke.key != "tab"
            || event.keystroke.modifiers != Modifiers::default()
            || !self.editor_focused()
            || self.composition().is_none()
            || self
                .documents
                .active()
                .and_then(emmet_syntax)
                .is_none_or(|syntax| !expansion_enabled(&self.settings, syntax, false))
        {
            return false;
        }
        self.commit_composition();
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        true
    }

    pub(crate) fn emmet_tab(&mut self, id: ActionId, cx: &mut Context<Self>) -> bool {
        id == ActionId::Indent
            && self.editor_focused()
            && self.composition().is_none()
            && self.expand_emmet(false, cx)
    }

    pub(crate) fn expand_emmet_action(&mut self, cx: &mut Context<Self>) {
        self.flush_pending_command(cx);
        if ActionId::ExpandEmmetAbbreviation
            .spec()
            .enabled(&self.action_context(), true)
        {
            self.expand_emmet(true, cx);
        }
    }

    fn expand_emmet(&mut self, explicit: bool, cx: &mut Context<Self>) -> bool {
        let plan = self
            .documents
            .active()
            .and_then(|doc| plan_expansion(doc, &self.settings, explicit));
        let plan = match plan {
            Some(Ok(plan)) => plan,
            Some(Err(error)) if explicit => {
                self.replace_dialog(Some(Dialog::notice(
                    "Could not expand Emmet abbreviation".into(),
                    error.to_string(),
                )));
                cx.notify();
                return false;
            }
            _ => return false,
        };
        self.apply_editor_transaction(plan.transaction, EditKind::Isolated, cx);
        if let Some(doc) = self
            .documents
            .active
            .and_then(|id| self.documents.get_mut(id))
            && doc.version != plan.version
        {
            doc.snippet = plan.snippet;
            cx.notify();
            return true;
        }
        false
    }
}

struct ExpansionPlan {
    transaction: Transaction,
    snippet: Option<SnippetSession>,
    version: u64,
}

fn plan_expansion(
    doc: &Document,
    settings: &Settings,
    explicit: bool,
) -> Option<Result<ExpansionPlan, EmmetError>> {
    let syntax = emmet_syntax(doc)?;
    let [selection] = doc.selections.selections.as_slice() else {
        return None;
    };
    if !expansion_enabled(settings, syntax, explicit)
        || !doc.valid_utf8
        || doc.read_only_reason.is_some()
        || !selection.is_empty()
        || doc.views.extras.column.block_for(&doc.selections).is_some()
    {
        return None;
    }
    let buffer = doc.buffer.as_ref()?;
    let caret = selection.head;
    let line_start = buffer.line_to_byte(buffer.byte_to_line(caret));
    let prefix = buffer.slice(line_start..caret).ok()?.to_string();
    let local = abbreviation_before(&prefix, prefix.len(), syntax)?;
    let range = line_start + local.start..caret;
    let abbreviation = &prefix[local];
    if !explicit && !tab_allowed(doc, buffer, syntax, abbreviation, &range) {
        return None;
    }
    let indent = crate::state::indent::newline_unit(&doc.indentation(settings));
    let base = &prefix[..prefix.len() - prefix.trim_start_matches([' ', '\t']).len()];
    Some(
        expand(
            abbreviation,
            &Options {
                syntax,
                indent: &indent,
            },
        )
        .and_then(|expansion| expansion_transaction(doc, range, expansion, base)),
    )
}

fn tab_allowed(
    doc: &Document,
    buffer: &Buffer,
    syntax: Syntax,
    abbreviation: &str,
    range: &Range<usize>,
) -> bool {
    let mut jsx = None;
    if syntax == Syntax::Jsx {
        let Some(head) = jsx_head(abbreviation).filter(|head| known_html_tag(head)) else {
            return false;
        };
        let line_end = buffer.line_to_byte(buffer.byte_to_line(range.end) + 1);
        if buffer.chunks(range.end..line_end).is_ok_and(|mut chunks| {
            chunks
                .find_map(|s| s.chars().next())
                .is_some_and(identifier_char)
        }) {
            return false;
        }
        jsx = Some(head);
    }

    let fallback;
    let tree = if let Some(tree) = doc.syntax.tree(doc.version) {
        tree
    } else {
        let Some(language) = language_for_path(&doc.path) else {
            return false;
        };
        fallback = match doc.syntax.caught_up_tree(language, buffer) {
            Some(tree) => tree,
            None => {
                let Ok(state) = SyntaxState::new(language, buffer) else {
                    return false;
                };
                state.snapshot()
            }
        };
        &fallback
    };
    match syntax {
        Syntax::Html => emmet_context::html(tree, buffer, range.clone()),
        Syntax::Css => emmet_context::css(tree, buffer, range.clone()),
        Syntax::Jsx => emmet_context::jsx(tree, buffer, range.clone(), jsx.unwrap()),
    }
}

fn expansion_transaction(
    doc: &Document,
    range: Range<usize>,
    expansion: Expansion,
    base: &str,
) -> Result<ExpansionPlan, EmmetError> {
    let text = expansion.text();
    let breaks: Vec<_> = text.match_indices('\n').map(|(offset, _)| offset).collect();
    if text
        .len()
        .saturating_add(base.len().saturating_mul(breaks.len()))
        > tempest_emmet::MAX_EXPANSION_BYTES
    {
        return Err(EmmetError {
            kind: ErrorKind::TooLarge,
            offset: range.len(),
        });
    }
    let text = if breaks.is_empty() || base.is_empty() {
        text
    } else {
        text.replace('\n', &format!("\n{base}"))
    };
    let mut stops: Vec<_> = expansion
        .tab_stops()
        .into_iter()
        .map(|offset| {
            let byte = range.start
                + offset
                + base.len() * breaks.partition_point(|&newline| newline < offset);
            vec![byte..byte]
        })
        .collect();
    let end = range.start + text.len();
    stops.push(vec![end..end]);
    let selections = SelectionSet::caret(stops[0][0].start);
    let snippet = SnippetSession::start(stops, &selections);
    let transaction = Transaction::new(
        vec![Change::new(range, text)],
        doc.selections.clone(),
        selections,
    );
    Ok(ExpansionPlan {
        transaction,
        snippet,
        version: doc.version,
    })
}

fn expansion_enabled(settings: &Settings, syntax: Syntax, explicit: bool) -> bool {
    settings.emmet_enabled && (explicit || syntax != Syntax::Jsx || settings.emmet_jsx)
}

fn emmet_syntax(doc: &Document) -> Option<Syntax> {
    if !doc.mode.language_features_enabled() {
        return None;
    }
    match doc.path.extension()?.to_str()? {
        "html" | "htm" => Some(Syntax::Html),
        "jsx" | "tsx" => Some(Syntax::Jsx),
        "css" | "scss" | "less" => Some(Syntax::Css),
        _ => None,
    }
}

fn identifier_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '$')
}

fn jsx_head(abbreviation: &str) -> Option<&str> {
    let first = abbreviation.trim_start_matches('(');
    if first.starts_with(['.', '#']) {
        return Some("div");
    }
    let head = first.split(|ch| !identifier_char(ch) && ch != '-').next()?;
    (!head.is_empty()).then_some(head)
}

fn known_html_tag(head: &str) -> bool {
    matches!(
        head,
        "a" | "abbr"
            | "address"
            | "area"
            | "article"
            | "aside"
            | "audio"
            | "b"
            | "base"
            | "bdi"
            | "bdo"
            | "blockquote"
            | "body"
            | "br"
            | "button"
            | "canvas"
            | "caption"
            | "cite"
            | "code"
            | "col"
            | "colgroup"
            | "data"
            | "datalist"
            | "dd"
            | "del"
            | "details"
            | "dfn"
            | "dialog"
            | "div"
            | "dl"
            | "dt"
            | "em"
            | "embed"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "head"
            | "header"
            | "hgroup"
            | "hr"
            | "html"
            | "i"
            | "iframe"
            | "img"
            | "input"
            | "ins"
            | "kbd"
            | "label"
            | "legend"
            | "li"
            | "link"
            | "main"
            | "map"
            | "mark"
            | "menu"
            | "meta"
            | "meter"
            | "nav"
            | "noscript"
            | "object"
            | "ol"
            | "optgroup"
            | "option"
            | "output"
            | "p"
            | "picture"
            | "pre"
            | "progress"
            | "q"
            | "rp"
            | "rt"
            | "ruby"
            | "s"
            | "samp"
            | "script"
            | "search"
            | "section"
            | "select"
            | "slot"
            | "small"
            | "source"
            | "span"
            | "strong"
            | "style"
            | "sub"
            | "summary"
            | "sup"
            | "table"
            | "tbody"
            | "td"
            | "template"
            | "textarea"
            | "tfoot"
            | "th"
            | "thead"
            | "time"
            | "title"
            | "tr"
            | "track"
            | "u"
            | "ul"
            | "var"
            | "video"
            | "wbr"
    )
}
