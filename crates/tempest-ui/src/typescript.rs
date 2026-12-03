use crate::{
    foundation::{Foundation, read_settings},
    state::{
        dialog::Dialog, documents::DocumentId, popup::Popup, settings, settings_write::edit_tsdk,
        typescript,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Context, Window};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tempest_project::jsonc::ConfigError;

pub(crate) enum SettingWrite {
    TypeScriptVersion,
    ServerMemory,
    InlineAuthor,
    Postfix,
    TailwindUnknownClass,
    StylelintEnabled,
    Emmet,
    InlineValues,
    Setting(&'static str),
    FrameworkLanguageServer,
    NpmRegistry,
}

impl Foundation {
    pub(crate) fn open_typescript_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.project_root.clone();
        let trusted = self.server_trust() == Some(true);
        let path = self.lsp_environment.path.clone();
        let current = self.settings.typescript_tsdk.clone();
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.begin_typescript_popup(max, window, cx);
        let generation = self.popup_generation;
        let loading = cx
            .background_executor()
            .spawn(async move { typescript::rows(root.as_deref(), trusted, &path, &current) });
        cx.spawn(async move |this, cx| {
            let rows = loading.await;
            let _ = this.update(cx, |this, cx| {
                if this.popup_generation != generation {
                    return;
                }
                let popup = this.popup.as_mut().expect("TypeScript picker");
                let mut state =
                    Popup::list_only(rows.iter().map(|row| row.item.clone()).collect(), max);
                if let Some(current) = state
                    .filtered
                    .iter()
                    .position(|entry| rows[entry.index].current)
                {
                    state.select(current);
                }
                popup.state = state;
                popup.typescript = Some(rows);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn choose_typescript_version(&mut self, tsdk: &str, cx: &mut Context<Self>) {
        if let Err((title, detail)) = self.write_typescript_setting(tsdk, cx) {
            self.replace_dialog(Some(Dialog::notice(title.into(), detail)));
        }
        cx.notify();
    }

    fn write_typescript_setting(
        &mut self,
        tsdk: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), (&'static str, String)> {
        self.write_setting(
            |source| edit_tsdk(source, tsdk),
            SettingWrite::TypeScriptVersion,
            cx,
        )
    }

    pub(crate) fn write_setting(
        &mut self,
        edit: impl FnOnce(&str) -> Result<(String, settings::Settings), ConfigError>,
        change: SettingWrite,
        cx: &mut Context<Self>,
    ) -> Result<(), (&'static str, String)> {
        let write_error = |error: io::Error| ("Could not update settings.json", error.to_string());
        let Some(directory) = self.config_directory.clone() else {
            return Err((
                "Could not update settings.json",
                "The settings folder is unavailable.".into(),
            ));
        };
        let path = directory.join("settings.json");
        let destination = settings_destination(&path).map_err(write_error)?;
        let tab = self
            .documents
            .tabs
            .iter()
            .find(|doc| {
                doc.path == path
                    || doc.path == destination
                    || doc.key().is_some_and(|key| key.path() == destination)
            })
            .map(|doc| doc.id);
        if let Some(id) = tab {
            self.flush_document_syntax(id, cx);
            self.documents.prepare_document(id);
            let doc = self.documents.get(id).expect("settings tab");
            if doc.dirty || doc.file.is_none() {
                return Err((
                    "Save settings.json first",
                    match change {
                        SettingWrite::TypeScriptVersion =>
                            "Finish saving the settings tab before choosing a TypeScript version.".into(),
                        SettingWrite::ServerMemory =>
                            "Finish saving the settings tab before changing the TypeScript memory limit.".into(),
                        SettingWrite::InlineAuthor =>
                            "Finish saving the settings tab before changing the inline author hint.".into(),
                        SettingWrite::Postfix =>
                            "Finish saving the settings tab before changing postfix templates.".into(),
                        SettingWrite::TailwindUnknownClass =>
                            "Finish saving the settings tab before changing Tailwind hints.".into(),
                        SettingWrite::StylelintEnabled =>
                            "Finish saving the settings tab before changing Stylelint.".into(),
                        SettingWrite::Emmet =>
                            "Finish saving the settings tab before changing Emmet.".into(),
                        SettingWrite::InlineValues =>
                            "Finish saving the settings tab before changing inline values.".into(),
                        SettingWrite::Setting(name) =>
                            format!("Finish saving the settings tab before changing {name}."),
                        SettingWrite::FrameworkLanguageServer =>
                            "Finish saving the settings tab before changing a framework language server.".into(),
                        SettingWrite::NpmRegistry =>
                            "Finish saving the settings tab before changing npm registry checks.".into(),
                    },
                ));
            }
        }
        // Read, validate, and write in this UI turn so the clean tab cannot
        // gain unsaved edits between the dirty check and publication.
        let source = match fs::read_to_string(&destination) {
            Ok(source) => Some(source),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                return Err(("Fix settings.json first", error.to_string()));
            }
            Err(error) => return Err(write_error(error)),
        };
        let exists = source.is_some();
        let source = source.unwrap_or_else(settings::default_file);
        let (edited, settings) =
            edit(&source).map_err(|error| ("Fix settings.json first", error.to_string()))?;
        if edited != source {
            #[cfg(test)]
            if let Some(before_publish) = self.test_before_settings_publish.take() {
                before_publish(&destination);
            }
            let latest_destination = settings_destination(&path).map_err(write_error)?;
            let latest = settings_bytes(&latest_destination).map_err(write_error)?;
            let same_source = latest_destination == destination
                && latest.as_deref() == exists.then_some(source.as_bytes());
            if !same_source
                || !publish_settings(&destination, exists, &edited).map_err(write_error)?
            {
                let mut detail = match change {
                    SettingWrite::TypeScriptVersion => {
                        self.apply_settings(read_settings(&directory), cx);
                        "Choose the TypeScript version again to use the current settings."
                            .to_owned()
                    }
                    SettingWrite::ServerMemory => {
                        "Try the restart again to use the current settings.".to_owned()
                    }
                    SettingWrite::InlineAuthor => {
                        self.apply_settings(read_settings(&directory), cx);
                        "Change the inline author hint again to use the current settings."
                            .to_owned()
                    }
                    SettingWrite::Postfix => {
                        self.apply_settings(read_settings(&directory), cx);
                        "Toggle the template again to use the current settings.".to_owned()
                    }
                    SettingWrite::TailwindUnknownClass => {
                        self.apply_settings(read_settings(&directory), cx);
                        "Toggle Tailwind hints again to use the current settings.".to_owned()
                    }
                    SettingWrite::StylelintEnabled => {
                        self.apply_settings(read_settings(&directory), cx);
                        "Toggle Stylelint again to use the current settings.".to_owned()
                    }
                    SettingWrite::Emmet => {
                        self.apply_settings(read_settings(&directory), cx);
                        "Toggle Emmet again to use the current settings.".to_owned()
                    }
                    SettingWrite::InlineValues => {
                        self.apply_settings(read_settings(&directory), cx);
                        self.sync_debug_inline_values();
                        "Toggle inline values again to use the current settings.".to_owned()
                    }
                    SettingWrite::Setting(name) => {
                        self.apply_settings(read_settings(&directory), cx);
                        format!("Change {name} again to use the current settings.")
                    }
                    SettingWrite::FrameworkLanguageServer => {
                        self.apply_settings(read_settings(&directory), cx);
                        "Toggle the framework language server again to use the current settings."
                            .to_owned()
                    }
                    SettingWrite::NpmRegistry => {
                        self.apply_settings(read_settings(&directory), cx);
                        "Toggle npm registry checks again to use the current settings.".to_owned()
                    }
                };
                if latest_destination == destination
                    && let Some(id) = tab
                    && let Err(error) = self.reload_picker_settings_tab(id, &destination, cx)
                {
                    detail.push_str(&format!(" Could not reload the settings tab: {error}"));
                }
                return Err(("settings.json changed on disk", detail));
            }
        }
        self.apply_settings(Ok(settings), cx);
        self.sync_debug_inline_values();
        if edited != source
            && let Some(id) = tab
        {
            self.reload_picker_settings_tab(id, &destination, cx)
                .map_err(|error| ("Could not reload settings.json", error))?;
        }
        Ok(())
    }

    fn reload_picker_settings_tab(
        &mut self,
        id: DocumentId,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let version = self.documents.get(id).expect("settings tab").version;
        let opened = tempest_project::open_file_with_limit(
            path,
            crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes,
        )
        .map_err(|error| error.to_string())?;
        self.documents.complete_reload(id, version, opened)?;
        self.reconcile_document_bookmarks(id);
        self.request_syntax(id, Vec::new(), cx);
        self.reset_caret(cx);
        Ok(())
    }
}

fn settings_destination(path: &Path) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(path.to_owned()),
        Err(error) => Err(error),
    }
}

fn settings_bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn publish_settings(path: &Path, exists: bool, edited: &str) -> io::Result<bool> {
    if exists {
        tempest_project::atomic::write(path, edited.as_bytes())?;
        return Ok(true);
    }
    tempest_project::create_config_file(path, edited.as_bytes())?;
    Ok(settings_bytes(path)?.as_deref() == Some(edited.as_bytes()))
}
