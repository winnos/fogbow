use crate::{
    foundation::Foundation,
    state::{
        diagnostics::Severity,
        json::{JSON_SERVER, SchemaStatus},
        scenes::JsonScene,
    },
};
use gpui::{Context, Window};
use std::path::Path;

pub fn fixture(scene: JsonScene) -> (&'static str, &'static str) {
    match scene {
        JsonScene::Diagnostics => (
            "package.json",
            r#"{
  "name": "squall-demo",
  "version": "1.0.0",
  "type": "hybrid",
  "private": "yes",
  "scripts": {
    "test": "node --test"
  }
}
"#,
        ),
        JsonScene::StrictComment => (
            "data.json",
            r#"{
  // This file uses strict JSON.
  "theme": "squall",
  "window": {
    "title": "Tempest",
    "zoom": 1
  },
}
"#,
        ),
        JsonScene::JsoncComments => (
            ".vscode/settings.json",
            r#"{
  // Comments and trailing commas are allowed here.
  "editor.tabSize": 4,
  "files.trimTrailingWhitespace": true,
  "files.exclude": {
    "**/.cache": true,
  },
}
"#,
        ),
        JsonScene::Json5Highlight => (
            "app.config.json5",
            r#"{
  // Local development defaults.
  name: 'Squall',
  color: 0x2a,
  window: {
    zoom: 1.25,
    focus: true,
  },
}
"#,
        ),
        JsonScene::Offline => (
            "theme.json",
            r#"{
  "$schema": "https://example.invalid/theme.schema.json",
  "name": "Squall",
  "editor": {
    "showLineNumbers": true
  }
}
"#,
        ),
    }
}

impl Foundation {
    pub fn arrange_json_scene(
        &mut self,
        scene: JsonScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_root.as_deref() != Some(root) {
            self.open_project(root.to_owned(), cx);
            window.set_window_title(&crate::project_switch::window_title(root));
        }
        let path = root.join(fixture(scene).0);
        if self.documents.active().is_none_or(|doc| doc.path != path) {
            self.open_document(path, cx);
            self.focus_editor(window, cx);
        }
        self.hold_scene_caret(cx);
    }

    pub fn json_scene_ready(&self, scene: JsonScene) -> bool {
        let Some(doc) = self.documents.active() else {
            return false;
        };
        if !doc.path.ends_with(fixture(scene).0)
            || !self.active_syntax_ready()
            || !self.json_validation_ready(doc.id)
        {
            return false;
        }
        let mut diagnostics = doc
            .diagnostics
            .entries
            .iter()
            .filter(|entry| entry.server == JSON_SERVER);
        let status = self.json_status_for(doc.id);
        match scene {
            JsonScene::Diagnostics => {
                matches!(status, Some(SchemaStatus::Resolved { name, .. }) if name == "package")
                    && diagnostics
                        .filter(|entry| entry.severity == Severity::Error)
                        .count()
                        >= 2
            }
            JsonScene::StrictComment => {
                status == Some(&SchemaStatus::None)
                    && diagnostics
                        .filter(|entry| entry.severity == Severity::Error)
                        .count()
                        >= 2
            }
            JsonScene::JsoncComments | JsonScene::Json5Highlight => {
                status == Some(&SchemaStatus::None) && diagnostics.next().is_none()
            }
            JsonScene::Offline => {
                matches!(status, Some(SchemaStatus::Offline { .. }))
                    && diagnostics.any(|entry| entry.severity == Severity::Info)
            }
        }
    }
}
