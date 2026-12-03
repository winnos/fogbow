use super::dock::Side;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ViewMode {
    #[default]
    Normal,
    DistractionFree,
    Zen,
    Presentation,
}

impl ViewMode {
    pub(crate) fn hides_chrome(self) -> bool {
        self != Self::Normal
    }

    pub(crate) fn needs_full_screen(self) -> bool {
        matches!(self, Self::Zen | Self::Presentation)
    }

    pub(crate) fn persisted_name(self) -> &'static str {
        match self {
            Self::Normal | Self::Presentation => "normal",
            Self::DistractionFree => "distraction-free",
            Self::Zen => "zen",
        }
    }

    pub(crate) fn restore(name: Option<&str>) -> Self {
        match name {
            Some("distraction-free") => Self::DistractionFree,
            Some("zen") => Self::Zen,
            _ => Self::Normal,
        }
    }
}

#[derive(Default)]
pub(crate) struct ViewModeState {
    mode: ViewMode,
    revealed: [bool; 3],
}

impl ViewModeState {
    pub(crate) fn mode(&self) -> ViewMode {
        self.mode
    }

    pub(crate) fn set(&mut self, mode: ViewMode) {
        self.mode = mode;
        self.revealed = [false; 3];
    }

    pub(crate) fn toggle_target(&self, mode: ViewMode) -> ViewMode {
        if self.mode == mode {
            ViewMode::Normal
        } else {
            mode
        }
    }

    pub(crate) fn full_screen_lost(&mut self) -> bool {
        if !self.mode.needs_full_screen() {
            return false;
        }
        self.set(ViewMode::Normal);
        true
    }

    pub(crate) fn hides_chrome(&self) -> bool {
        self.mode.hides_chrome()
    }

    pub(crate) fn suppresses(&self, side: Side) -> bool {
        self.hides_chrome() && !self.revealed[side.index()]
    }

    pub(crate) fn reveal(&mut self, side: Side) {
        self.revealed[side.index()] = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_mode_transitions_reset_suppression_on_each_side() {
        use ViewMode::*;
        let modes = [Normal, DistractionFree, Zen, Presentation];
        for from in modes {
            for to in modes {
                let mut state = ViewModeState::default();
                state.set(from);
                for side in Side::ALL {
                    assert_eq!(state.suppresses(side), from.hides_chrome());
                }
                state.reveal(Side::Right);
                assert!(!state.suppresses(Side::Right));
                assert_eq!(state.suppresses(Side::Left), from.hides_chrome());
                assert_eq!(state.suppresses(Side::Bottom), from.hides_chrome());
                let next = state.toggle_target(to);
                state.set(next);
                assert_eq!(state.mode(), if to == from { Normal } else { to });
                for side in Side::ALL {
                    assert_eq!(state.suppresses(side), next.hides_chrome());
                }
            }
        }
    }

    #[test]
    fn view_mode_full_screen_loss_exits_only_zen_and_presentation() {
        use ViewMode::*;
        let mut state = ViewModeState::default();
        for (mode, after) in [
            (Normal, Normal),
            (DistractionFree, DistractionFree),
            (Zen, Normal),
            (Presentation, Normal),
        ] {
            state.set(mode);
            assert_eq!(state.full_screen_lost(), mode != after);
            assert_eq!(state.mode(), after);
        }
    }
}
