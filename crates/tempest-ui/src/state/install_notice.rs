//! Decide whether an evaluated package installation warrants a notice.

use tempest_run::{
    Detected,
    install::{Freshness, NoticeState, Reason, install_line},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Shown {
    Hidden,
    Card {
        manager: &'static str,
        line: &'static str,
        reason: String,
    },
}

pub struct Assessment {
    pub detected: Detected,
    pub freshness: Freshness,
    pub fingerprint: String,
}

impl Assessment {
    pub fn is_stale(&self) -> bool {
        matches!(self.freshness, Freshness::Stale(_))
    }

    // Missing modules need an install even at the fingerprint of an earlier install.
    pub fn requires_install(&self, saved: &NoticeState) -> bool {
        match self.freshness {
            Freshness::Stale(Reason::MissingModules) => true,
            Freshness::Stale(_) => saved.installed.as_ref() != Some(&self.fingerprint),
            Freshness::Fresh | Freshness::NotApplicable => false,
        }
    }
}

pub fn decide(
    assessment: &Assessment,
    saved: &NoticeState,
    trusted: bool,
    installing: bool,
    suppressed: bool,
) -> Shown {
    let Freshness::Stale(reason) = assessment.freshness else {
        return Shown::Hidden;
    };
    if !trusted
        || installing
        || suppressed
        || !assessment.requires_install(saved)
        || saved.dismissed.as_ref() == Some(&assessment.fingerprint)
    {
        return Shown::Hidden;
    }

    let manager = assessment.detected.label();
    let reason = match reason {
        Reason::MissingModules => format!("{manager} dependencies are missing"),
        Reason::MissingMarker => format!("{manager} install metadata is missing"),
        Reason::ManifestChanged => format!("package.json changed since the last {manager} install"),
        Reason::LockfileChanged => format!("The lockfile changed since the last {manager} install"),
    };
    Shown::Card {
        manager,
        line: install_line(assessment.detected.manager),
        reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_run::PackageManager;

    fn stale() -> Assessment {
        Assessment {
            detected: Detected {
                manager: PackageManager::Pnpm,
                yarn: None,
            },
            freshness: Freshness::Stale(Reason::MissingModules),
            fingerprint: "current".into(),
        }
    }

    #[test]
    fn offers_the_detected_install_and_explains_why() {
        let mut assessment = stale();
        assessment.freshness = Freshness::Stale(Reason::ManifestChanged);
        assert_eq!(
            decide(&assessment, &NoticeState::default(), true, false, false),
            Shown::Card {
                manager: "pnpm",
                line: "pnpm install",
                reason: "package.json changed since the last pnpm install".into(),
            },
        );
    }

    #[test]
    fn hides_without_trust() {
        assert_eq!(
            decide(&stale(), &NoticeState::default(), false, false, false),
            Shown::Hidden
        );
    }

    #[test]
    fn hides_for_a_fresh_install() {
        let mut assessment = stale();
        assessment.freshness = Freshness::Fresh;
        assert_eq!(
            decide(&assessment, &NoticeState::default(), true, false, false),
            Shown::Hidden
        );
    }

    #[test]
    fn hides_without_a_manifest() {
        let mut assessment = stale();
        assessment.freshness = Freshness::NotApplicable;
        assert_eq!(
            decide(&assessment, &NoticeState::default(), true, false, false),
            Shown::Hidden
        );
    }

    #[test]
    fn hides_for_the_installed_fingerprint() {
        let mut assessment = stale();
        assessment.freshness = Freshness::Stale(Reason::LockfileChanged);
        let saved = NoticeState {
            installed: Some("current".into()),
            dismissed: None,
        };
        assert_eq!(
            decide(&assessment, &saved, true, false, false),
            Shown::Hidden
        );
    }

    #[test]
    fn missing_modules_offer_an_install_at_the_installed_fingerprint() {
        let saved = NoticeState {
            installed: Some("current".into()),
            dismissed: None,
        };
        assert_eq!(
            decide(&stale(), &saved, true, false, false),
            Shown::Card {
                manager: "pnpm",
                line: "pnpm install",
                reason: "pnpm dependencies are missing".into(),
            },
        );
        let saved = NoticeState {
            dismissed: Some("current".into()),
            ..saved
        };
        assert_eq!(decide(&stale(), &saved, true, false, false), Shown::Hidden);
    }

    #[test]
    fn hides_for_the_dismissed_fingerprint() {
        let saved = NoticeState {
            installed: None,
            dismissed: Some("current".into()),
        };
        assert_eq!(decide(&stale(), &saved, true, false, false), Shown::Hidden);
    }

    #[test]
    fn hides_until_the_running_install_exits() {
        assert_eq!(
            decide(&stale(), &NoticeState::default(), true, true, false),
            Shown::Hidden
        );
    }

    #[test]
    fn a_failed_install_hides_the_notice_until_the_next_trigger() {
        let assessment = stale();
        let saved = NoticeState::default();
        assert_eq!(
            decide(&assessment, &saved, true, false, true),
            Shown::Hidden
        );
        assert!(matches!(
            decide(&assessment, &saved, true, false, false),
            Shown::Card { .. }
        ));
    }

    #[test]
    fn an_install_input_change_rearms_both_fingerprints() {
        let saved = NoticeState {
            installed: Some("older".into()),
            dismissed: Some("old".into()),
        };
        assert!(matches!(
            decide(&stale(), &saved, true, false, false),
            Shown::Card { .. }
        ));
    }
}
