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
        JsonScene::SchemaMapped => (
            "app.config.json",
            r#"{
  "name": "squall-demo",
  "version": 1,
  "private": true
}
"#,
        ),
        JsonScene::SettingsSchema => (
            "tempest-settings/settings.json",
            r#"{
  // Editor font size is limited to 10–32 pixels.
  "theme": "system",
  "editor.fontSize": 40,
  "editor.tabSize": 4,
}
"#,
        ),
        JsonScene::CompletionKeys => (
            "tsconfig.json",
            r#"{
  "compilerOptions": {
    "target": "ES2022",
    "strict": true
  },
  "include": ["src/**/*.ts"]
}
"#,
        ),
        JsonScene::CompletionValues => (
            "tsconfig.json",
            r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "esnext",
    "strict": true
  }
}
"#,
        ),
        JsonScene::Hover => (
            "package.json",
            r#"{
  "name": "squall-demo",
  "version": "1.0.0",
  "private": true,
  "scripts": {
    "test": "node --test"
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
        match scene {
            JsonScene::SchemaMapped if self.settings.json_schemas.0.is_empty() => {
                let mapping = r#"{"json.schemas":{"*.config.json":"package"}}"#;
                self.settings.json_schemas =
                    crate::state::settings::load(&self.settings, Some(mapping))
                        .expect("valid scene mapping")
                        .json_schemas;
                cx.notify();
            }
            JsonScene::SettingsSchema => {
                let directory = path.parent().expect("scene config directory");
                if self
                    .config_comment_paths
                    .as_ref()
                    .is_none_or(|paths| paths.directory() != directory)
                {
                    self.config_directory = Some(directory.to_owned());
                    self.config_comment_paths =
                        Some(tempest_syntax::CommentConfigPaths::new(directory));
                    cx.notify();
                }
            }
            _ => {}
        }
        if self.documents.active().is_none_or(|doc| doc.path != path) {
            self.open_document(path, cx);
            self.focus_editor(window, cx);
        } else if let Some(doc) = self.documents.active()
            && self.json_validation_ready(doc.id)
        {
            let source = fixture(scene).1;
            let target = match scene {
                JsonScene::CompletionKeys if !doc.completion.has_state() => Some("\"str"),
                JsonScene::CompletionValues if !doc.completion.has_state() => Some("\"module\": "),
                JsonScene::Hover if !self.diagnostic_hover.caret_anchored() => Some("\"na"),
                _ => None,
            };
            if let Some(target) = target {
                let caret = source.find(target).unwrap() + target.len();
                self.select_at(caret, false, false, cx);
                if scene == JsonScene::Hover {
                    self.show_hover(cx);
                } else {
                    self.trigger_completion(cx);
                }
            }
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
            JsonScene::SchemaMapped => {
                matches!(
                    status,
                    Some(SchemaStatus::Resolved {
                        name,
                        source: tempest_json::SchemaSource::UserMapping,
                        ..
                    }) if name == "package"
                ) && diagnostics.next().is_some_and(|entry| {
                    entry.severity == Severity::Error && entry.code.as_deref() == Some("type")
                }) && diagnostics.next().is_none()
            }
            JsonScene::SettingsSchema => {
                matches!(status, Some(SchemaStatus::Resolved { name, .. }) if name == "Tempest settings")
                    && diagnostics.next().is_some_and(|entry| {
                        entry.severity == Severity::Error
                            && entry.code.as_deref() == Some("maximum")
                    })
                    && diagnostics.next().is_none()
            }
            JsonScene::CompletionKeys => self.json_completion_ready("strict", true),
            JsonScene::CompletionValues => self.json_completion_ready("\"esnext\"", false),
            JsonScene::Hover => {
                self.hover_request.is_none()
                    && self.diagnostic_hover.shown()
                    && self.diagnostic_card_bounds.get().width > 0.
                    && self.hover_documentation.documentation.is_some()
            }
        }
    }
}
