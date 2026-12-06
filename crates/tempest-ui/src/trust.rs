use crate::{
    foundation::Foundation,
    state::{dialog::Dialog, trust::FolderTrust},
};
use gpui::Context;
use std::path::PathBuf;

impl Foundation {
    /// The caller supplies app support, or an isolated directory for a scene.
    pub fn begin_folder_trust(&mut self, directory: PathBuf, cx: &mut Context<Self>) {
        let Some(folder) = self.project_root.clone() else {
            return;
        };
        self.begin_git_trust(directory.clone());
        self.folder_trust = None;
        self.sync_python_interpreters(false, cx);
        self.sync_python_language_server(cx);
        let root = folder.clone();
        let task = cx
            .background_executor()
            .spawn(async move { FolderTrust::load(folder, directory) });
        cx.spawn(async move |this, cx| {
            let trust = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.project_root.as_ref() != Some(&root) {
                    return;
                }
                if trust.answer().is_none() {
                    this.clear_menu(cx);
                    this.tooltips.hide_on_input();
                    this.replace_dialog(Some(Dialog::trust(root.to_string_lossy().into_owned())));
                }
                this.folder_trust = Some(trust);
                this.detect_repository(cx);
                this.sync_language_server(cx);
                this.refresh_cargo_run(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// None blocks server discovery until the folder's answer is settled.
    pub fn server_trust(&self) -> Option<bool> {
        self.folder_trust.as_ref().and_then(FolderTrust::answer)
    }
    pub fn trust_dialog_visible(&self) -> bool {
        self.dialog.as_ref().is_some_and(Dialog::is_trust)
    }
    pub fn answer_folder_trust(&mut self, trusted: bool, cx: &mut Context<Self>) {
        if !self.trust_dialog_visible() || self.dialog.as_ref().is_some_and(|d| d.busy) {
            return;
        }
        let Some(mut trust) = self.folder_trust.take() else {
            return;
        };
        if !trusted {
            trust.dont_trust();
            self.folder_trust = Some(trust);
            self.dialog = None;
            self.detect_repository(cx);
            self.sync_language_server(cx);
            cx.notify();
            return;
        }
        self.dialog.as_mut().unwrap().busy = true;
        let root = self.project_root.clone();
        let task = cx
            .background_executor()
            .spawn(async move { trust.persist() });
        cx.spawn(async move |this, cx| {
            let (trust, result) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.project_root != root {
                    return;
                }
                this.folder_trust = Some(trust);
                this.replace_dialog(result.err().map(|error| {
                    Dialog::notice("Could not trust folder".into(), error.to_string())
                }));
                this.detect_repository(cx);
                this.sync_language_server(cx);
                this.refresh_cargo_run(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::dialog::Choice;
    use crate::{state::theme::Appearance, theme_adapter::ThemeAdapter};
    use gpui::TestAppContext;

    #[gpui::test]
    fn untrusted_folder_prompts_before_any_server_start(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Dự án thử");
        std::fs::create_dir(&folder).unwrap();
        let directory = temp.path().join("store");
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_project(folder, cx);
            view.begin_folder_trust(directory.clone(), cx);
            assert_eq!(view.server_trust(), None);
            view
        });
        let owner = window.root(cx).unwrap();
        cx.run_until_parked();
        owner.update(cx, |view, cx| {
            assert_eq!(
                view.server_trust(),
                None,
                "a prompt cannot authorize a server"
            );
            assert!(view.trust_dialog_visible());
            view.respond_dialog(Choice::DontTrust, cx);
            assert_eq!(view.server_trust(), Some(false));
            view.begin_folder_trust(directory.clone(), cx);
        });
        cx.run_until_parked();
        owner.update(cx, |view, cx| {
            assert!(view.trust_dialog_visible(), "Don't Trust must prompt again");
            assert_eq!(view.server_trust(), None);
            view.respond_dialog(Choice::Trust, cx);
            assert_eq!(view.server_trust(), None, "persistence is still pending");
            assert!(view.dialog.as_ref().unwrap().busy);
        });
        cx.run_until_parked();
        owner.update(cx, |view, cx| {
            assert_eq!(view.server_trust(), Some(true));
            assert!(view.dialog.is_none());
            view.begin_folder_trust(directory, cx);
            assert_eq!(view.server_trust(), None);
        });
        cx.run_until_parked();
        owner.read_with(cx, |view, _| {
            assert_eq!(view.server_trust(), Some(true));
            assert!(view.dialog.is_none(), "persisted trust skips the prompt");
        });
    }
}
