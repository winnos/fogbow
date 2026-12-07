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

pub(crate) fn legacy_string_is_true(value: &str) -> bool {
    value == "1" || value.eq_ignore_ascii_case("yes") || value.eq_ignore_ascii_case("true")
}

#[cfg(test)]
mod tests {
    use super::{DoubleClick, legacy_string_is_true, resolve};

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
    fn legacy_string_coercion_accepts_documented_truthy_values() {
        for value in ["1", "YES", "yes", "TrUe", "true"] {
            assert!(legacy_string_is_true(value), "{value:?}");
        }
        for value in ["", "0", "NO", "False", "2", " 1", "Y", "T"] {
            assert!(!legacy_string_is_true(value), "{value:?}");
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
