//! File suggestions for a committed @ token in the prompt.
use std::{ops::Range, path::PathBuf, sync::Arc};

use gpui::{prelude::*, *};
use tempest_text::{Change, EditKind, SelectionSet, Transaction};

use crate::{
    foundation::Foundation,
    state::{
        line_input::LineInput,
        popup::{Effect, Files, ListState, Popup},
    },
    theme_adapter::{ThemeAdapter, color, length},
};

#[derive(PartialEq, Eq)]
struct Token {
    range: Range<usize>,
    query: String,
}

fn token(input: &LineInput) -> Option<Token> {
    let selection = input.selections.selections[0];
    if !selection.is_empty() {
        return None;
    }
    let row = input.buffer.byte_to_line(selection.head);
    let start = input.buffer.line_to_byte(row);
    let prefix = input.buffer.slice(start..selection.head).ok()?.to_string();
    let word = prefix.rsplit(char::is_whitespace).next()?;
    let query = word.strip_prefix('@')?;
    let suffix = input
        .buffer
        .slice(selection.head..input.buffer.line_to_byte(row + 1))
        .ok()?
        .to_string();
    let remaining = suffix.split(char::is_whitespace).next()?.len();
    Some(Token {
        range: selection.head - word.len()..selection.head + remaining,
        query: query.into(),
    })
}

pub(crate) struct Mention {
    root: PathBuf,
    token: Token,
    index: Option<Arc<Files>>,
    pub(crate) popup: Popup,
    requested: Option<String>,
    task: Option<Task<()>>,
}

impl Foundation {
    fn active_mention_token(&self) -> Option<Token> {
        if !self.agent_chat_composer_focused() || self.agent_discovery_scope().is_none() {
            return None;
        }
        let token = token(&self.agent_chat.composer.input)?;
        (self.agent_chat.composer.dismissed_mention != Some(token.range.start)).then_some(token)
    }

    pub(crate) fn sync_agent_mention(&mut self, cx: &mut Context<Self>) {
        let current = self.active_mention_token();
        let composer = &mut self.agent_chat.composer;
        let Some(token) = current else {
            composer.mention = None;
            if self::token(&composer.input).map(|token| token.range.start)
                != composer.dismissed_mention
            {
                composer.dismissed_mention = None;
            }
            return;
        };
        let root = self.project_root.as_ref().unwrap();
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        if composer
            .mention
            .as_ref()
            .is_none_or(|mention| mention.root != *root)
        {
            let index = self
                .quick_open_index
                .as_ref()
                .filter(|index| index.root == *root)
                .cloned();
            let mut mention = Mention {
                root: root.clone(),
                token,
                index,
                popup: Popup::indexing(max),
                requested: None,
                task: None,
            };
            if mention.index.is_none() {
                let root = root.clone();
                let index = cx.background_spawn(async move {
                    tempest_project::index_files_with_skipped(&root)
                        .map(|(paths, _)| Arc::new(Files::new(root, paths, max)))
                });
                mention.task = Some(cx.spawn(async move |view, cx| {
                    let index = index.await;
                    let _ = view.update(cx, |view, cx| {
                        let Some(mention) = &mut view.agent_chat.composer.mention else {
                            return;
                        };
                        mention.task = None;
                        match index {
                            Ok(index) => mention.index = Some(index),
                            Err(_) => mention.popup = Popup::new(Vec::new(), max),
                        }
                        cx.notify();
                    });
                }));
            }
            composer.mention = Some(mention);
        } else {
            composer.mention.as_mut().unwrap().token = token;
        }
        let mention = composer.mention.as_mut().unwrap();
        let Some(index) = mention.index.as_ref() else {
            return;
        };
        let query = &mention.token.query;
        if mention.requested.as_ref() == Some(query) {
            return;
        }
        mention.requested = Some(query.clone());
        if query.is_empty() {
            mention.task = None;
            mention.popup = index.initial.clone();
            return;
        }
        mention.popup = Popup::indexing(max);
        let index = index.clone();
        let query = query.clone();
        let matching = cx.background_spawn(async move { index.matching(&query) });
        mention.task = Some(cx.spawn(async move |view, cx| {
            let popup = matching.await;
            let _ = view.update(cx, |view, cx| {
                if let Some(mention) = &mut view.agent_chat.composer.mention {
                    mention.task = None;
                    mention.popup = popup;
                    cx.notify();
                }
            });
        }));
    }

    pub(crate) fn agent_mention_key(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        if key.modifiers != Modifiers::default() {
            return false;
        }
        let key = match key.key.as_str() {
            "tab" | "enter" => "enter",
            key @ ("up" | "down" | "escape") => key,
            _ => return false,
        };
        let Some(token) = self.active_mention_token() else {
            return false;
        };
        if key == "escape" {
            let composer = &mut self.agent_chat.composer;
            composer.mention = None;
            composer.dismissed_mention = Some(token.range.start);
        } else if let Some(mention) = &mut self.agent_chat.composer.mention
            && mention.token == token
            && mention.popup.query() == token.query
            && let Effect::Accept(index) = mention.popup.key(key)
        {
            self.accept_agent_mention(index, cx);
        }
        cx.notify();
        true
    }

    fn accept_agent_mention(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(token) = self.active_mention_token() else {
            return;
        };
        let now = self.input_now();
        let started = self.input_started();
        let composer = &mut self.agent_chat.composer;
        let Some(mention) = composer
            .mention
            .as_ref()
            .filter(|mention| mention.token == token && mention.popup.query() == token.query)
        else {
            return;
        };
        let Some(path) = mention
            .index
            .as_ref()
            .and_then(|files| files.paths.get(index))
            .cloned()
        else {
            return;
        };
        let input = &mut composer.input;
        if input.composition().is_some() {
            return;
        }
        let caret = token.range.start;
        let tx = Transaction::new(
            vec![Change::new(token.range, "")],
            input.selections.clone(),
            SelectionSet::caret(caret),
        );
        input.apply(&tx, EditKind::Isolated, now);
        composer.mention = None;
        if !composer.mentioned_files.contains(&path) {
            composer.mentioned_files.push(path);
        }
        self.record_edit(started);
        self.reset_caret(cx);
        cx.notify();
    }

    pub(crate) fn agent_mention_view(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let mention = self.agent_chat.composer.mention.as_ref()?;
        let popup = &mention.popup;
        let s = &a.scales;
        let c = &a.theme.color;
        Some(
            div()
                .id("agent-chat-mentions")
                .debug_selector(|| "agent-chat-mentions".into())
                .flex()
                .flex_col()
                .bg(color(c.surface_chrome))
                .border_t(length(s.border.hairline))
                .border_color(color(c.border_subtle))
                .text_color(color(c.text_primary))
                .children(
                    match popup.state() {
                        ListState::Indexing => Some("Looking for files…"),
                        ListState::NoResults => Some("No matching files"),
                        ListState::Results => None,
                    }
                    .map(|text| div().px(length(s.space.step_2)).child(text)),
                )
                .children(popup.visible.clone().map(|row| {
                    let index = popup.filtered[row].index;
                    let label = popup.items[index].text.clone();
                    let selector = format!("agent-chat-mention-{label}");
                    div()
                        .id(("agent-chat-mention", index))
                        .debug_selector(move || selector.clone())
                        .px(length(s.space.step_2))
                        .py(length(s.space.step_1))
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .when(popup.selected == Some(row), |el| {
                            el.bg(color(c.fill_selected))
                        })
                        .hover(|style| style.bg(color(c.fill_hover)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.commit_composition();
                            this.accept_agent_mention(index, cx);
                            window.notify_text_input_changed(&this.agent_chat.composer.focus);
                        }))
                        .child(div().truncate().child(label))
                })),
        )
    }
}
