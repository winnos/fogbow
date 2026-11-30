//! Feed clipboard changes into the app-wide history.

use std::path::PathBuf;

use gpui::{App, ClipboardEntry, ClipboardItem, Global};

use crate::state::{clipboard_history::Model, settings::Settings};

#[cfg(any(target_os = "macos", test))]
pub(crate) const PRIVATE_PASTEBOARD_TYPES: [&str; 2] = [
    "org.nspasteboard.ConcealedType",
    "org.nspasteboard.TransientType",
];

pub trait PasteboardProbe: 'static {
    fn change_count(&self) -> Option<i64>;
    fn private_marked(&self) -> bool;
}

/// A constant count prevents scenes and measurements from importing the system clipboard.
pub struct FixedProbe;

impl PasteboardProbe for FixedProbe {
    fn change_count(&self) -> Option<i64> {
        Some(0)
    }

    fn private_marked(&self) -> bool {
        false
    }
}

pub fn native_probe() -> Box<dyn PasteboardProbe> {
    #[cfg(target_os = "macos")]
    {
        crate::pasteboard::native()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Box::new(FixedProbe)
    }
}

struct History {
    model: Model,
    probe: Box<dyn PasteboardProbe>,
    last_count: Option<i64>,
}

impl Global for History {}

impl History {
    fn record(&mut self, item: &ClipboardItem) -> bool {
        if let [ClipboardEntry::String(entry)] = item.entries() {
            return self.model.push(&entry.text, entry.metadata.clone());
        }
        // ClipboardItem::text also turns a file list into text. Only import string entries.
        let text: String = item
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                ClipboardEntry::String(entry) => Some(entry.text.as_str()),
                _ => None,
            })
            .collect();
        self.model.push(&text, None)
    }
}

pub fn install(
    probe: Box<dyn PasteboardProbe>,
    _directory: PathBuf,
    settings: Option<&Settings>,
    cx: &mut App,
) {
    let capacity = settings.map_or_else(
        || Settings::default().clipboard_history_size,
        |settings| settings.clipboard_history_size,
    );
    cx.set_global(History {
        model: Model::new(capacity as usize),
        last_count: probe.change_count(),
        probe,
    });
}

pub(crate) fn write(item: ClipboardItem, cx: &mut App) {
    if !cx.has_global::<History>() {
        cx.write_to_clipboard(item);
        return;
    }

    sync(cx);
    let copied = item.clone();
    cx.write_to_clipboard(item);
    let history = cx.global_mut::<History>();
    history.record(&copied);
    history.last_count = history.probe.change_count();
}

pub(crate) fn sync(cx: &mut App) -> bool {
    let Some(history) = cx.try_global::<History>() else {
        return false;
    };
    let Some(count) = history.probe.change_count() else {
        return false;
    };
    if history.last_count == Some(count) {
        return false;
    }

    let item = if history.probe.private_marked() {
        None
    } else {
        let item = cx.read_from_clipboard();
        // An outside write can replace the data after the types were checked.
        if history.probe.change_count() != Some(count) {
            return false;
        }
        item
    };
    let history = cx.global_mut::<History>();
    history.last_count = Some(count);
    item.is_some_and(|item| history.record(&item))
}

pub(crate) fn apply_settings(settings: &Settings, cx: &mut App) {
    if cx.has_global::<History>() {
        cx.global_mut::<History>()
            .model
            .set_capacity(settings.clipboard_history_size as usize);
    }
}

pub(crate) fn read<R>(cx: &App, f: impl FnOnce(&Model) -> R) -> Option<R> {
    cx.try_global::<History>().map(|history| f(&history.model))
}

pub(crate) fn remove(ids: &[u64], cx: &mut App) {
    if cx.has_global::<History>() {
        cx.global_mut::<History>().model.remove(ids);
    }
}
