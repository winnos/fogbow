use crate::{
    foundation::Foundation,
    state::{dialog::Dialog, popup::Popup, settings, settings_write::edit_tsdk, typescript},
    theme_adapter::ThemeAdapter,
};
use gpui::{Context, Window};
use std::{fs, io, path::Path};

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
            self.dialog = Some(Dialog::notice(title.into(), detail));
        }
        cx.notify();
    }

    fn write_typescript_setting(
        &mut self,
        tsdk: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), (&'static str, String)> {
        let write_error = |error: io::Error| ("Could not update settings.json", error.to_string());
        let Some(directory) = &self.config_directory else {
            return Err((
                "Could not update settings.json",
                "The settings folder is unavailable.".into(),
            ));
        };
        let path = directory.join("settings.json");
        let destination = match path.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => path.clone(),
            Err(error) => return Err(write_error(error)),
        };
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
                    "Finish saving the settings tab before choosing a TypeScript version.".into(),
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
        let (edited, settings) = edit_tsdk(&source, tsdk)
            .map_err(|error| ("Fix settings.json first", error.to_string()))?;
        if edited != source {
            publish_settings(&destination, exists, &edited).map_err(write_error)?;
        }
        self.apply_settings(Ok(settings), cx);
        if edited != source
            && let Some(id) = tab
        {
            let version = self.documents.get(id).expect("settings tab").version;
            let reload = tempest_project::open_file_with_limit(
                &destination,
                crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes,
            )
            .map_err(|error| error.to_string())
            .and_then(|opened| self.documents.complete_reload(id, version, opened));
            reload.map_err(|error| ("Could not reload settings.json", error))?;
            self.request_syntax(id, Vec::new(), cx);
            self.reset_caret(cx);
        }
        Ok(())
    }
}

fn publish_settings(path: &Path, exists: bool, edited: &str) -> io::Result<()> {
    if exists {
        return tempest_project::atomic::write(path, edited.as_bytes());
    }
    tempest_project::create_config_file(path, edited.as_bytes())?;
    if fs::read(path)? != edited.as_bytes() {
        return Err(io::Error::other(
            "settings.json changed. Choose the version again.",
        ));
    }
    Ok(())
}
