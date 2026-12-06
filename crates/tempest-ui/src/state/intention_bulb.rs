//! The caret snapshot and cached code actions for the inline lightbulb.
use super::{diagnostics::Severity, documents::DocumentId};
use tempest_lsp::code_action::Action;
use tempest_lsp::web::ServerKind;
use tempest_project::DocumentKey;
use tempest_text::Selection;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub epoch: u64,
    pub generation: u64,
    pub document: DocumentId,
    pub version: u64,
    pub key: DocumentKey,
    pub selection: Selection,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Caret {
    pub target: Target,
    pub line: usize,
    pub diagnostics_revision: u64,
}

pub(crate) struct Probe {
    pub caret: Caret,
    pub actions: Option<Vec<Action>>,
    pub bulb: Option<Bulb>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bulb {
    Available,
    Error,
}

impl Bulb {
    pub fn from_actions(
        actions: &[Action],
        line_severity: Option<Severity>,
        server: Option<ServerKind>,
    ) -> Option<Self> {
        let mut bulb = None;
        for action in actions
            .iter()
            .filter(|action| action.is_supported_for(server))
        {
            match action
                .kind
                .as_deref()
                .and_then(|kind| kind.split('.').next())
            {
                None | Some("quickfix") => {
                    let error = match action.raw["diagnostics"].as_array() {
                        Some(diagnostics) if !diagnostics.is_empty() => diagnostics
                            .iter()
                            .any(|d| matches!(d["severity"].as_u64(), None | Some(1 | 2))),
                        _ => line_severity.is_some_and(|severity| severity <= Severity::Warning),
                    };
                    if error {
                        return Some(Self::Error);
                    }
                    bulb = Some(Self::Available);
                }
                Some("refactor")
                    if !action
                        .kind
                        .as_deref()
                        .is_some_and(|kind| kind.starts_with("refactor.move.")) =>
                {
                    bulb = Some(Self::Available);
                }
                _ => (),
            }
        }
        bulb
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_refactors_alone_do_not_light_the_bulb() {
        let mut actions = ["refactor.move.file", "refactor.move.newFile"].map(|kind| Action {
            title: "Move".into(),
            kind: Some(kind.into()),
            preferred: false,
            edit: None,
            command: None,
            raw: serde_json::json!({"kind":kind}).into(),
        });
        assert!(actions.iter().all(Action::is_supported));
        assert!(Bulb::from_actions(&actions, None, None).is_none());

        actions[0].kind = Some("refactor.inline.variable".into());
        assert!(Bulb::from_actions(&actions, None, None) == Some(Bulb::Available));
    }
}
