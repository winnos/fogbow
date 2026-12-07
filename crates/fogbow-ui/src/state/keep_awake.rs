use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    Off,
    WhileRunning,
    On,
}

pub(crate) fn should_hold(mode: Mode, sessions_active: bool) -> bool {
    match mode {
        Mode::Off => false,
        Mode::WhileRunning => sessions_active,
        Mode::On => true,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Held {
    Off,
    Idle,
    Active,
    On,
    Failed,
}

#[cfg(test)]
mod tests {
    use super::{Mode, should_hold};

    #[test]
    fn keep_awake_policy_covers_each_mode_with_and_without_sessions() {
        for (mode, idle, active) in [
            (Mode::Off, false, false),
            (Mode::WhileRunning, false, true),
            (Mode::On, true, true),
        ] {
            assert_eq!(should_hold(mode, false), idle, "{mode:?} when idle");
            assert_eq!(should_hold(mode, true), active, "{mode:?} when active");
        }
    }
}
