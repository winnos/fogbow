use gpui::Context;

use crate::{
    foundation::Foundation,
    state::{keep_awake::Mode, runs::Run},
};

impl Foundation {
    pub(crate) fn active_status_runs(&self) -> impl Iterator<Item = &Run> {
        self.runs
            .model
            .entries()
            .iter()
            .filter(|run| !run.console_only && run.state.can_stop())
    }

    pub(crate) fn sync_status_items(&self, cx: &mut Context<Self>) {
        self.sync_keep_awake(None, cx);
    }

    pub(crate) fn sync_keep_awake(&self, mode: Option<Mode>, cx: &mut Context<Self>) {
        let active = self.active_status_runs().next().is_some()
            || self.tests.state.running
            || self.debug.session_active();
        crate::keep_awake::sync(cx.entity_id(), mode, active, cx);
    }
}
