//! Back and Forward replay canonical locations without involving a server.
use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        navigation::{Direction, Location, Request},
    },
};
use gpui::{Context, Window};

impl Foundation {
    pub(crate) fn sync_navigation_history(&mut self) {
        for (key, old, new) in self.documents.history_edits.borrow_mut().drain(..) {
            self.history.edited(&key, &old, &new);
        }
    }

    pub fn navigate_history(
        &mut self,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let action = match direction {
            Direction::Back => ActionId::Back,
            Direction::Forward => ActionId::Forward,
        };
        if !action.spec().enabled(&self.action_context(), true) || self.menu.is_some() {
            return;
        }
        self.sync_navigation_history();
        let target = self.history.target(direction).unwrap().clone();
        self.focus_editor(window, cx);
        self.break_edit_run();
        self.tooltips.hide_on_input();
        let request = self.navigation.checkpoint(&self.documents, 0);
        let current = Location::active(&self.documents);
        if self
            .documents
            .tabs
            .iter()
            .any(|doc| doc.key() == Some(&target.key))
        {
            self.finish_history(direction, request, current, target, None, cx);
            return;
        }
        self.history_pending = true;
        let path = target.key.path().to_owned();
        let root = self.project_root.clone();
        let read = cx
            .background_executor()
            .spawn(async move { crate::document_view::read_document(path, root) });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.history_pending = false;
                if !this.navigation.origin_current(&request, &this.documents)
                    || this.dialog.is_some()
                    || this.menu.is_some()
                {
                    cx.notify();
                    return;
                }
                match result {
                    Ok((opened, config)) => {
                        let key = opened.disk.key().clone();
                        this.finish_history(direction, request, current, target, Some(opened), cx);
                        this.documents.configure_open(&key, config);
                    }
                    Err(error) => {
                        this.dialog = Some(crate::state::dialog::Dialog::notice(
                            "Could not open location".into(),
                            error.to_string(),
                        ));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }
    fn finish_history(
        &mut self,
        direction: Direction,
        request: Request,
        current: Option<Location>,
        target: Location,
        opened: Option<tempest_project::OpenedFile>,
        cx: &mut Context<Self>,
    ) {
        if !self.navigation.origin_current(&request, &self.documents) {
            return;
        }
        let Some(id) = self.documents.activate_navigation(&target.key, opened) else {
            return;
        };
        self.history.moved(direction, current);
        self.place_navigation(id, target.byte, cx);
    }
}

#[cfg(test)]
mod tests;
