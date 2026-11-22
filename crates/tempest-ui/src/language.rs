//! Language features share one per-frame synchronization and input notification path.
use crate::foundation::Foundation;
use gpui::*;

#[cfg(test)]
thread_local! {
    pub(crate) static SELECTION_NOTIFICATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Foundation {
    pub(crate) fn sync_language_features(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
    }

    pub fn notify_selection_changed(&self, cx: &mut Context<Self>) {
        let focus = self.focus_handle.clone();
        cx.defer(move |cx| {
            for handle in cx.windows() {
                let _ = cx.update_window(handle, |_, window, _| {
                    if focus.is_focused(window) {
                        #[cfg(test)]
                        SELECTION_NOTIFICATIONS.with(|count| count.set(count.get() + 1));
                        window.notify_text_input_changed(&focus);
                    }
                });
            }
        });
    }
}
