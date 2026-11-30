//! Feed clipboard changes into the app-wide history.

use std::{path::PathBuf, sync::Arc};

use gpui::{App, ClipboardEntry, ClipboardItem, Global, Task};

use crate::state::{clipboard_history::Model, clipboard_store::Store, settings::Settings};

#[cfg(any(target_os = "macos", test))]
pub(crate) const PRIVATE_PASTEBOARD_TYPES: [&str; 2] = [
    "org.nspasteboard.ConcealedType",
    "org.nspasteboard.TransientType",
];

pub trait PasteboardProbe: 'static {
    fn import_on_install(&self) -> bool {
        true
    }

    fn change_count(&self) -> Option<i64>;
    fn private_marked(&self) -> bool;
}

/// A constant count prevents scenes and measurements from importing the system clipboard.
pub struct FixedProbe;

impl PasteboardProbe for FixedProbe {
    fn import_on_install(&self) -> bool {
        false
    }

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

pub(crate) struct History {
    model: Model,
    probe: Box<dyn PasteboardProbe>,
    last_count: Option<i64>,
    store: Arc<Store>,
    _store_task: Option<Task<()>>,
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
    directory: PathBuf,
    settings: Option<&Settings>,
    cx: &mut App,
) {
    let capacity = settings.map_or_else(
        || Settings::default().clipboard_history_size,
        |settings| settings.clipboard_history_size,
    ) as usize;
    let persist = settings.map(|settings| settings.clipboard_history_persist);
    let store = Arc::new(Store::new(directory, persist));
    let model = if persist == Some(true) {
        Model::restore(store.load().unwrap_or_default(), capacity)
    } else {
        Model::new(capacity)
    };
    let import_on_install = probe.import_on_install();
    let last_count = if import_on_install {
        None
    } else {
        probe.change_count()
    };
    cx.set_global(History {
        model,
        last_count,
        probe,
        store,
        _store_task: None,
    });
    if persist == Some(false) {
        schedule_store(cx);
    }
    if import_on_install {
        sync(cx);
    }
    cx.on_app_quit(|cx| {
        if let Some(history) = cx.try_global::<History>() {
            flush_store(&history.store);
        }
        async {}
    })
    .detach();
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
    let changed = history.record(&copied);
    history.last_count = history.probe.change_count();
    if changed {
        save(cx);
    }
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
    let changed = item.is_some_and(|item| history.record(&item));
    if changed {
        save(cx);
    }
    changed
}

pub(crate) fn apply_settings(settings: &Settings, cx: &mut App) {
    if cx.has_global::<History>() {
        let history = cx.global_mut::<History>();
        let previous_len = history.model.len();
        history
            .model
            .set_capacity(settings.clipboard_history_size as usize);
        let trimmed = history.model.len() != previous_len;
        if settings.clipboard_history_persist && history.store.is_unconfigured() {
            history
                .model
                .restore_older(history.store.load().unwrap_or_default());
        }
        if history
            .store
            .configure(settings.clipboard_history_persist, trimmed, || {
                history.model.export()
            })
        {
            schedule_store(cx);
        }
    }
}

pub(crate) fn read<R>(cx: &App, f: impl FnOnce(&Model) -> R) -> Option<R> {
    cx.try_global::<History>().map(|history| f(&history.model))
}

pub(crate) fn remove(ids: &[u64], cx: &mut App) {
    if cx.has_global::<History>() {
        let model = &mut cx.global_mut::<History>().model;
        let previous_len = model.len();
        model.remove(ids);
        if model.len() != previous_len {
            save(cx);
        }
    }
}

fn save(cx: &mut App) {
    let history = cx.global::<History>();
    if history.store.queue_save(|| history.model.export()) {
        schedule_store(cx);
    }
}

fn schedule_store(cx: &mut App) {
    let executor = cx.background_executor().clone();
    let history = cx.global_mut::<History>();
    let store = Arc::clone(&history.store);
    // Replacing the task cancels work that has not started. The serial store
    // still owns the latest pending operation and orders running work.
    history._store_task = Some(executor.spawn(async move { flush_store(&store) }));
}

fn flush_store(store: &Store) {
    if let Err(error) = store.flush() {
        log::warn!(
            "Could not update clipboard history on disk ({:?})",
            error.kind()
        );
    }
}

#[cfg(test)]
pub(crate) fn store(cx: &App) -> Arc<Store> {
    Arc::clone(&cx.global::<History>().store)
}

pub(crate) fn seed_scene(entries: &[&str], cx: &mut App) {
    let history = cx.global_mut::<History>();
    let mut model = Model::new(Settings::default().clipboard_history_size as usize);
    for text in entries {
        model.push(text, None);
    }
    history.model = model;
}

pub(crate) fn seed_perf_history(model: Model, cx: &mut App) {
    assert!(crate::measurement::record(|m| m.edit_assist.is_some()).unwrap_or(false));
    cx.global_mut::<History>().model = model;
}
