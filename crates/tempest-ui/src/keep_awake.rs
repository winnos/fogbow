use std::{collections::HashSet, io};

use gpui::{App, EntityId, Global};
use tempest_process::power::IdleSleepAssertion;

use crate::state::keep_awake::{Held, Mode, should_hold};

const ASSERTION_NAME: &str = "Tempest is keeping this Mac awake";

#[derive(Default)]
struct Holder {
    mode: Mode,
    active: HashSet<EntityId>,
    assertion: Option<io::Result<IdleSleepAssertion>>,
    quitting: bool,
}

impl Global for Holder {}

impl Holder {
    fn reconcile(&mut self, name: &str) {
        let wanted = !self.quitting && should_hold(self.mode, !self.active.is_empty());
        if !wanted {
            self.assertion = None;
        } else if self.assertion.is_none() {
            // Keep an acquisition error until the assertion is no longer wanted.
            self.assertion = Some(IdleSleepAssertion::hold(name));
        }
    }

    fn held(&self) -> Held {
        match (&self.assertion, self.mode) {
            (Some(Err(_)), _) => Held::Failed,
            (Some(Ok(_)), Mode::On) => Held::On,
            (Some(Ok(_)), Mode::WhileRunning) => Held::Active,
            (None, Mode::WhileRunning) if !self.quitting => Held::Idle,
            _ => Held::Off,
        }
    }
}

// Settings updates supply the mode. Renders and worker events only report activity,
// since another workbench may still have an older settings snapshot.
pub(crate) fn sync(workbench: EntityId, mode: Option<Mode>, active: bool, cx: &mut App) {
    if let Some(holder) = cx.try_global::<Holder>()
        && (holder.quitting
            || (mode.is_none_or(|mode| mode == holder.mode)
                && active == holder.active.contains(&workbench)))
    {
        return;
    }
    let before = held(cx);
    let holder = cx.default_global::<Holder>();
    if let Some(mode) = mode {
        holder.mode = mode;
    }
    if active {
        holder.active.insert(workbench);
    } else {
        holder.active.remove(&workbench);
    }
    holder.reconcile(ASSERTION_NAME);
    if before != holder.held() {
        cx.refresh_windows();
    }
}

pub(crate) fn forget(workbench: EntityId, cx: &mut App) {
    sync(workbench, None, false, cx);
}

pub(crate) fn release(cx: &mut App) {
    let holder = cx.default_global::<Holder>();
    holder.quitting = true;
    holder.assertion = None;
}

pub(crate) fn held(cx: &App) -> Held {
    cx.try_global::<Holder>().map_or(Held::Off, Holder::held)
}

#[cfg(all(test, target_os = "macos"))]
#[path = "keep_awake_tests.rs"]
mod tests;
