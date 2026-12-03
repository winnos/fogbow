use gpui::{AppContext as _, Context, Keystroke, Modifiers, Window};
use std::path::Path;

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    state::{
        dialog::Dialog,
        dock::ToolWindowId,
        focus::FocusRegion,
        popup::{Item, Popup},
        scratch,
        tree::SCRATCHES_KEY,
    },
    theme_adapter::ThemeAdapter,
};

impl Foundation {
    pub(crate) fn open_scratch_language_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_root.is_none()
            || self.project_switch_waiting
            || self.quit_started
            || self.scratch_create.is_some()
        {
            return;
        }
        let items = scratch::languages()
            .iter()
            .map(|language| Item {
                text: language.label.clone(),
                enabled: true,
            })
            .collect();
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.open_owned_popup(Owned::ScratchLanguage, Popup::new(items, max), window, cx);
    }

    pub(crate) fn choose_scratch_language(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.input_composition().is_some() {
            return;
        }
        self.close_popup(window, cx);
        let Some(project) = self.project_root.clone() else {
            return;
        };
        let Some(app_support) = self.config_directory.clone() else {
            self.replace_dialog(Some(Dialog::notice(
                "Could not create scratch file".into(),
                "The application support folder is unavailable.".into(),
            )));
            return;
        };
        let language = &scratch::languages()[index];
        let create = cx
            .background_executor()
            .spawn(async move { scratch::create(&app_support, language) });
        self.scratch_create = Some(cx.spawn(async move |this, cx| {
            let result = create.await;
            let _ = this.update(cx, |this, cx| {
                this.scratch_create = None;
                if let Ok(path) = &result
                    && let Some(root) = path.parent()
                {
                    this.scratches_root = Some(root.to_owned());
                    this.refresh_project_scratches(cx);
                    refresh_other_project_scratches(root.to_owned(), cx);
                }
                if this.project_root.as_ref() == Some(&project)
                    && !this.project_switch_waiting
                    && !this.quit_started
                {
                    match result {
                        Ok(path) => this.open_document(path, cx),
                        Err(error) => this.replace_dialog(Some(Dialog::notice(
                            "Could not create scratch file".into(),
                            error.to_string(),
                        ))),
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn scratch_label(&self, path: &std::path::Path) -> Option<String> {
        scratch::display(self.scratches_root.as_deref()?, path)
    }

    pub(crate) fn scratch_root_for(&self, path: &Path) -> Option<&Path> {
        self.scratches_root
            .as_deref()
            .filter(|root| scratch::relative(root, path).is_some())
    }

    pub(crate) fn refresh_project_scratches(&self, cx: &mut Context<Self>) {
        if let (Some(tree), Some(root)) = (&self.project, &self.scratches_root) {
            tree.update(cx, |tree, cx| tree.refresh_scratches(root.clone(), cx));
        }
    }

    pub(crate) fn cancel_scratch_rename_composition(&mut self, cx: &mut Context<Self>) -> bool {
        if self.input_composition().is_none()
            || self
                .tree_edit
                .as_ref()
                .and_then(|edit| edit.original.as_deref())
                .and_then(|path| self.scratch_root_for(path))
                .is_none()
        {
            return false;
        }
        self.clear_composition();
        self.reset_caret(cx);
        true
    }

    pub(crate) fn scratch_tree_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) -> bool {
        if key.modifiers != Modifiers::default()
            || self.popup.is_some()
            || !self.focus.owns(FocusRegion::Tree)
            || !self.dock.showing(ToolWindowId::Project)
        {
            return false;
        }
        let Some(tree) = self.project.as_ref() else {
            return false;
        };
        let state = &tree.read(cx).state;
        if !state.has_scratches() {
            return false;
        }
        let selected = state
            .selected()
            .filter(|key| key.starts_with(SCRATCHES_KEY));
        match (key.key.as_str(), selected) {
            ("up" | "down", _) => {
                tree.update(cx, |tree, cx| tree.step_selection(key.key == "down", cx));
            }
            ("enter", Some(selected)) => {
                let selected = selected.to_vec();
                tree.update(cx, |tree, cx| tree.activate(selected, cx));
            }
            ("delete" | "backspace", Some(selected)) => {
                let Some(path) = state.row_for_key(selected).map(|entry| entry.path.clone()) else {
                    return false;
                };
                if self.refactor.applying {
                    self.refactor_busy_notice(cx);
                } else {
                    self.request_trash(path, cx);
                }
            }
            _ => return false,
        }
        true
    }
}

fn refresh_other_project_scratches(root: std::path::PathBuf, cx: &mut Context<Foundation>) {
    let creator = cx.entity().entity_id();
    cx.defer(move |cx| {
        for handle in cx.windows() {
            let _ = cx.update_window(handle, |_, window, cx| {
                let view = window.root::<Foundation>().flatten().or_else(|| {
                    let shell = window.root::<gpui_component::Root>().flatten()?;
                    shell.read(cx).view().clone().downcast::<Foundation>().ok()
                });
                if let Some(view) = view
                    && view.entity_id() != creator
                {
                    view.update(cx, |view, cx| {
                        if view.scratches_root.as_deref() == Some(root.as_path()) {
                            view.refresh_project_scratches(cx);
                        }
                    });
                }
            });
        }
    });
}
