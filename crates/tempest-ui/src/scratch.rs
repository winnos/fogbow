use gpui::{Context, Window};

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    state::{
        dialog::Dialog,
        popup::{Item, Popup},
        scratch,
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
                if let Ok(path) = &result {
                    this.scratches_root = path.parent().map(std::path::Path::to_owned);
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
}
