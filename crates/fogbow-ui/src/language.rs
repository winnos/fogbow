//! Language features share one per-frame synchronization and input notification path.
use crate::foundation::Foundation;
use crate::{
    actions,
    state::actions::{ActionContext, ActionId},
};
use gpui::*;

macro_rules! language_actions {
    ($($id:ident => $handler:ident,)*) => {
        fn register_language_actions(mut element: Stateful<Div>, context: &ActionContext, cx: &Context<Foundation>) -> Stateful<Div> {
            $(if ActionId::$id.spec().enabled(context, true) {
                element = element.on_action(cx.listener(|this, _: &actions::$id, _, cx| { this.$handler(cx); }));
            })*
            element
        }
    }
}
language_actions! {
    RestartLanguageServer => restart_language_server,
    ShowHover => show_hover,
    SignatureHelp => signature_help,
    TriggerCompletion => trigger_completion,
    GoToTypeDefinition => go_to_type_definition,
    GoToImplementation => go_to_implementation,
    NextProblem => next_problem,
    PreviousProblem => previous_problem,
    TypeScriptServerMenu => toggle_typescript_server_menu,
    RestartServerWithMoreMemory => restart_server_with_more_memory,
}
pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    let mut element = register_language_actions(element, context, cx);
    if ActionId::GoToSymbol.spec().enabled(context, true) {
        element = element.on_action(cx.listener(|this, _: &actions::GoToSymbol, window, cx| {
            this.open_workspace_symbols(window, cx);
        }));
    }
    if ActionId::FileStructure.spec().enabled(context, true) {
        element = element.on_action(cx.listener(|this, _: &actions::FileStructure, window, cx| {
            this.open_file_structure(window, cx);
        }));
    }
    element
}

#[cfg(test)]
thread_local! {
    pub(crate) static SELECTION_NOTIFICATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Foundation {
    pub fn restart_language_server(&mut self, cx: &mut Context<Self>) -> bool {
        let context = ActionContext {
            // Recovery and settings can restart the session from any tab.
            typescript_serves_active_document: true,
            ..self.action_context()
        };
        if !ActionId::RestartLanguageServer
            .spec()
            .enabled(&context, true)
        {
            return false;
        }
        self.drain_pending_accept(cx);
        let old = self.lsp_session.take().unwrap();
        self.lsp_epoch = self.lsp_epoch.wrapping_add(1);
        self.navigation.invalidate();
        self.diagnostic_hover.hide();
        self.stop_hover_documentation();
        self.close_signature();
        self.close_completion();
        self.stop_usages();
        self.lsp_status = Default::default();
        self.lsp_attached.clear();
        self.lsp_versions.clear();
        let web_servers = self.web_lsp.diagnostic_servers();
        for doc in &mut self.documents.tabs {
            doc.diagnostics.retain_servers(&web_servers);
            doc.held.retain_servers(&web_servers);
            doc.typescript_published = None;
            doc.lsp_edits = None;
        }
        self.lsp_restart_running = true;
        let style_exits = self.restart_code_style();
        let shutdown = crate::project_switch::track_shutdown(old, cx);
        cx.spawn(async move |this, cx| {
            shutdown.await;
            futures::future::join_all(style_exits).await;
            let _ = this.update(cx, |this, cx| {
                this.lsp_restart_running = false;
                cx.notify();
            });
        })
        .detach();
        self.sync_language_server(cx);
        self.revalidate_json_documents(cx);
        cx.notify();
        true
    }

    pub(crate) fn sync_language_features(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_hover(window, cx);
        self.sync_signature(window, cx);
        self.sync_completion(window, cx);
        self.sync_usages(cx);
        self.sync_symbols(window, cx);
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
