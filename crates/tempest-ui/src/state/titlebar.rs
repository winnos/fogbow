#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DoubleClick {
    Delegate,
    Minimize,
}

pub(crate) fn resolve(action: Option<&str>, legacy_minimize: Option<bool>) -> DoubleClick {
    if action.is_none() && legacy_minimize == Some(true) {
        DoubleClick::Minimize
    } else {
        DoubleClick::Delegate
    }
}

#[cfg(test)]
mod tests {
    use super::{DoubleClick, resolve};

    #[test]
    fn missing_or_false_legacy_preference_delegates_to_the_platform() {
        assert_eq!(resolve(None, None), DoubleClick::Delegate);
        assert_eq!(resolve(None, Some(false)), DoubleClick::Delegate);
    }

    #[test]
    fn legacy_true_minimizes_without_a_modern_preference() {
        assert_eq!(resolve(None, Some(true)), DoubleClick::Minimize);
    }

    #[test]
    fn explicit_modern_preference_takes_precedence_over_legacy_true() {
        for action in ["Maximize", "Fill", "Minimize", "None"] {
            assert_eq!(resolve(Some(action), Some(true)), DoubleClick::Delegate);
        }
    }

    #[test]
    fn every_modern_preference_delegates_whatever_the_legacy_preference_says() {
        for action in ["Maximize", "Fill", "Minimize", "None"] {
            for legacy in [None, Some(false), Some(true)] {
                assert_eq!(
                    resolve(Some(action), legacy),
                    DoubleClick::Delegate,
                    "{action} with legacy {legacy:?}"
                );
            }
        }
    }

    #[test]
    fn an_unrecognised_modern_preference_delegates_instead_of_falling_back_to_legacy() {
        for action in ["", "Zoom", "maximize", "minimize", "Minimise", "FullScreen"] {
            for legacy in [None, Some(false), Some(true)] {
                assert_eq!(
                    resolve(Some(action), legacy),
                    DoubleClick::Delegate,
                    "{action:?} with legacy {legacy:?}"
                );
            }
        }
    }
}
