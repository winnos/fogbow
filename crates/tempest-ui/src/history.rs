//! Back and Forward replay canonical locations without involving a server.
use crate::{
    document_view::ConfiguredOpen,
    foundation::Foundation,
    state::{
        actions::ActionId,
        navigation::{Direction, Location, Request},
    },
};
use gpui::{Context, Window};

impl Foundation {
    pub(crate) fn sync_navigation_history(&mut self) {
        for edit in self.documents.history_edits.borrow_mut().drain(..) {
            for (old, new) in edit.shifts {
                self.history.edited(&edit.key, &old, &new);
                self.outline.edited(&edit.key, &old, &new);
                for tab in &mut self.find_window.window.sessions {
                    if let crate::state::find_results::Source::Usages(query) = &mut tab.source
                        && query.origin == edit.key
                        && query.byte >= old.start
                    {
                        query.byte = if query.byte >= old.end {
                            new.end + (query.byte - old.end)
                        } else {
                            new.start
                        };
                    }
                }
            }
            self.history.record_edit(
                Location {
                    key: edit.key,
                    byte: edit.byte,
                },
                &edit.buffer,
            );
        }
        self.history.observe(Location::active(&self.documents));
        self.history.settle_recent(|location| {
            self.documents
                .tabs
                .iter()
                .find(|doc| doc.key() == Some(&location.key))?
                .buffer
                .as_ref()
                .map(|buffer| buffer.byte_to_line(location.byte))
        });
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
        self.focus_editor(window, cx);
        self.navigate_location(Some(direction), cx);
    }
    pub(crate) fn navigate_location(
        &mut self,
        direction: Option<Direction>,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_command(cx);
        self.sync_navigation_history();
        let target = match direction {
            Some(direction) => self.history.target(direction),
            None => self.history.edit_target(),
        };
        let Some(target) = target.cloned() else {
            return;
        };
        self.navigate_history_target(direction.map_or(Replay::LastEdit, Replay::from), target, cx);
    }

    pub(crate) fn navigate_to_location(&mut self, target: Location, cx: &mut Context<Self>) {
        self.flush_pending_command(cx);
        self.sync_navigation_history();
        self.navigate_history_target(Replay::Stored, target, cx);
    }

    fn navigate_history_target(
        &mut self,
        replay: Replay,
        target: Location,
        cx: &mut Context<Self>,
    ) {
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
            self.finish_history(replay, request, current, target, None, cx);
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
                    Ok(opened) => {
                        this.finish_history(replay, request, current, target, Some(opened), cx);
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
        replay: impl Into<Replay>,
        request: Request,
        current: Option<Location>,
        target: Location,
        opened: Option<ConfiguredOpen>,
        cx: &mut Context<Self>,
    ) {
        let replay = replay.into();
        if !self.navigation.origin_current(&request, &self.documents) {
            return;
        }
        if self.rename_destination_reserved(target.key.path()) {
            self.open_after_rename(move |view, cx| {
                view.finish_history(replay, request, current, target, opened, cx);
            });
            return;
        }
        let Some(id) = self.activate_configured_navigation(&target.key, opened) else {
            return;
        };
        let mut target = target;
        match replay {
            Replay::Stack(direction) => self.history.moved(direction, current),
            Replay::LastEdit => {
                self.history.visited_edit();
                if let Some(origin) = current.filter(|origin| origin != &target) {
                    self.history.jumped(origin, target.clone());
                }
            }
            Replay::Stored => {
                let buffer = self.documents.get(id).unwrap().buffer.as_ref().unwrap();
                target.byte = crate::state::input::landing(buffer, target.byte);
                if let Some(origin) = current.filter(|origin| origin != &target) {
                    self.history.jumped(origin, target.clone());
                } else {
                    self.history.record_visit(target.clone());
                }
            }
        }
        self.place_navigation(id, target.byte, cx);
    }
}

#[derive(Clone, Copy)]
enum Replay {
    Stack(Direction),
    LastEdit,
    Stored,
}

impl From<Direction> for Replay {
    fn from(direction: Direction) -> Self {
        Self::Stack(direction)
    }
}

#[cfg(test)]
mod tests;
