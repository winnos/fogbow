//! The caret snapshot and cached code actions for the inline lightbulb.
use super::{diagnostics::Severity, documents::DocumentId};
use tempest_lsp::code_action::Action;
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
    pub fn from_actions(actions: &[Action], line_severity: Option<Severity>) -> Option<Self> {
        let mut bulb = None;
        for action in actions.iter().filter(|action| action.is_supported()) {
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
                Some("refactor") => bulb = Some(Self::Available),
                _ => (),
            }
        }
        bulb
    }
}
