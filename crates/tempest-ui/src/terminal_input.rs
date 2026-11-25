//! Native text input for a terminal, which retains only the current marked text.
use crate::{
    actions,
    foundation::Foundation,
    state::{
        dock::ToolWindowId,
        terminal_keys::{Mods, encode},
    },
    terminal::TerminalPanel,
};
use gpui::{
    Bounds, ClipboardItem, Context, Entity, EntityInputHandler, FocusHandle, KeyDownEvent, Pixels,
    Point, UTF16Selection, Window,
};
use std::ops::Range;

pub(crate) struct GridInput {
    pub(crate) panel: Entity<TerminalPanel>,
    pub(crate) focus: Option<FocusHandle>,
    pub(crate) marked: Option<MarkedText>,
}

#[derive(Clone)]
pub(crate) struct MarkedText {
    pub(crate) text: String,
    pub(crate) selection: Range<usize>,
}

impl MarkedText {
    fn new(text: String, selection: Option<Range<usize>>) -> Self {
        let len = text.encode_utf16().count();
        let selection = selection.map_or(len..len, |selection| {
            let start = selection.start.min(len);
            start..selection.end.clamp(start, len)
        });
        Self { text, selection }
    }

    fn replace(&self, range: Range<usize>, text: &str) -> (String, usize) {
        let (bytes, adjusted) = utf16_range(&self.text, range);
        let mut result = self.text.clone();
        result.replace_range(bytes, text);
        (result, adjusted.start)
    }
}

fn utf16_range(text: &str, range: Range<usize>) -> (Range<usize>, Range<usize>) {
    let boundary = |offset| {
        let mut units = 0;
        for (byte, ch) in text.char_indices() {
            if units + ch.len_utf16() > offset {
                return (byte, units);
            }
            units += ch.len_utf16();
        }
        (text.len(), units)
    };
    let (start, start_utf16) = boundary(range.start);
    let (end, end_utf16) = boundary(range.end.max(range.start));
    (start..end, start_utf16..end_utf16)
}

impl TerminalPanel {
    fn mark(&self) -> Option<&MarkedText> {
        self.sessions.get(self.active)?.marked.as_ref()
    }

    pub(crate) fn finish_mark(&mut self, commit: bool, cx: &mut Context<Self>) -> bool {
        if let Some(session) = self.sessions.get_mut(self.active)
            && let Some(mark) = session.marked.take()
        {
            if commit {
                session.write(mark.text.into_bytes());
            }
            cx.notify();
            true
        } else {
            false
        }
    }
}

impl EntityInputHandler for TerminalPanel {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let mark = self.mark()?;
        let (bytes, actual) = utf16_range(&mark.text, range);
        *adjusted_range = Some(actual);
        Some(mark.text[bytes].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        self.sessions.get(self.active)?;
        Some(UTF16Selection {
            range: self.mark().map_or(0..0, |mark| mark.selection.clone()),
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.mark().map(|mark| 0..mark.text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.finish_mark(true, cx);
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.finish_mark(true, cx);
            if let Some(session) = self.sessions.get(self.active) {
                session.paste(&text);
            }
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.sessions.get_mut(self.active) {
            let mark = session.marked.take();
            let bytes = match (mark, range) {
                (Some(mark), Some(range)) => mark.replace(range, text).0.into_bytes(),
                _ => text.as_bytes().to_vec(),
            };
            session.write(bytes);
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.sessions.get_mut(self.active) {
            let (text, start) = match (session.marked.as_ref(), range) {
                (Some(mark), Some(range)) => mark.replace(range, text),
                _ => (text.to_owned(), 0),
            };
            let selection = selection.map(|selection| {
                start.saturating_add(selection.start)..start.saturating_add(selection.end)
            });
            session.marked = (!text.is_empty()).then(|| MarkedText::new(text, selection));
            cx.notify();
        }
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        cursor_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(cursor_bounds)
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Foundation {
    pub(crate) fn terminal_focused(&self) -> bool {
        self.dock_focused() && self.dock.active == ToolWindowId::Terminal
    }

    pub(crate) fn commit_terminal_mark(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = &self.terminal
            && panel.read(cx).mark().is_some()
            && panel.update(cx, |panel, cx| panel.finish_mark(true, cx))
        {
            window.notify_text_input_changed(&self.focus_handle);
        }
    }

    pub(crate) fn activate_terminal_session(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = &self.terminal
            && index < panel.read(cx).sessions.len()
            && index != panel.read(cx).active
        {
            self.commit_terminal_mark(window, cx);
            panel.update(cx, |panel, cx| {
                panel.active = index;
                cx.notify();
            });
        }
    }

    pub(crate) fn terminal_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let passthrough = actions::terminal_blocks_keystroke(key, cx);
        let Some(panel) = &self.terminal else {
            return passthrough;
        };
        let mods = key.modifiers;
        panel.update(cx, |panel, cx| {
            let Some(session) = panel.sessions.get(panel.active) else {
                return passthrough;
            };
            let encoded = encode(
                &key.key,
                Mods {
                    shift: mods.shift,
                    control: mods.control,
                    alt: mods.alt,
                    command: mods.platform,
                },
                session.grid.emulator.lock().app_cursor(),
            );
            if panel.mark().is_some()
                && matches!(key.key.as_str(), "enter" | "escape")
                && !mods.platform
            {
                panel.finish_mark(key.key == "enter", cx);
                window.notify_text_input_changed(&self.focus_handle);
                return true;
            }
            let bytes = encoded.or_else(|| {
                // Disabling a printable user chord still lets its text reach the PTY.
                if passthrough && !mods.control {
                    key.key_char.as_ref().map(|text| text.as_bytes().to_vec())
                } else {
                    None
                }
            });
            if let Some(bytes) = bytes {
                if panel.finish_mark(true, cx) {
                    window.notify_text_input_changed(&self.focus_handle);
                }
                panel.sessions[panel.active].write(bytes);
                return true;
            }
            passthrough
        })
    }
}
