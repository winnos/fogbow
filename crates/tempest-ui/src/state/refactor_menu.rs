//! Fixed refactoring families and their selection policies.
use super::actions::ActionId;
use tempest_lsp::code_action::Action;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Family {
    Variable,
    Constant,
    Function,
    TypeAlias,
    Interface,
    Inline,
    Export,
    Destructure,
    Move,
}

#[derive(Clone, Copy)]
enum Scope {
    Innermost,
    Outermost,
    Choose,
}

impl Family {
    pub(crate) const ALL: [Self; 9] = [
        Self::Variable,
        Self::Constant,
        Self::Function,
        Self::TypeAlias,
        Self::Interface,
        Self::Inline,
        Self::Export,
        Self::Destructure,
        Self::Move,
    ];

    pub(crate) const fn bit(self) -> u16 {
        1 << self as u16
    }

    pub(crate) fn id(self) -> ActionId {
        match self {
            Self::Variable => ActionId::ExtractVariable,
            Self::Constant => ActionId::ExtractConstant,
            Self::Function => ActionId::ExtractFunction,
            Self::TypeAlias => ActionId::ExtractTypeAlias,
            Self::Interface => ActionId::ExtractInterface,
            Self::Inline => ActionId::InlineSymbol,
            Self::Export => ActionId::ConvertExport,
            Self::Destructure => ActionId::ConvertParametersToObject,
            Self::Move => ActionId::MoveSymbol,
        }
    }

    pub(crate) fn matches(self, action: &Action) -> bool {
        let kind = match self {
            // TypeScript offers one extraction family with several scope levels.
            Self::Variable | Self::Constant => "refactor.extract.constant",
            Self::Function => "refactor.extract.function",
            Self::TypeAlias => "refactor.extract.type",
            Self::Interface => "refactor.extract.interface",
            Self::Inline => "refactor.inline.variable",
            Self::Export => "refactor.rewrite.export",
            Self::Destructure => "refactor.rewrite.parameters.toDestructured",
            Self::Move => "refactor.move",
        };
        action.is_supported()
            && action.kind.as_deref().is_some_and(|candidate| {
                candidate == kind
                    || candidate
                        .strip_prefix(kind)
                        .is_some_and(|suffix| suffix.starts_with('.'))
            })
            && (!matches!(self, Self::Variable) || constant_scope(action) == Some(0))
    }

    const fn scope(self) -> Scope {
        match self {
            Self::Variable => Scope::Innermost,
            Self::Constant => Scope::Outermost,
            _ => Scope::Choose,
        }
    }

    pub(crate) fn choices(self, actions: Vec<Action>) -> Vec<Action> {
        let mut matches: Vec<_> = actions
            .into_iter()
            .filter(|action| self.matches(action))
            .collect();
        match self.scope() {
            Scope::Innermost => matches.truncate(1),
            Scope::Outermost => {
                matches = matches
                    .into_iter()
                    .max_by_key(constant_scope)
                    .into_iter()
                    .collect();
            }
            Scope::Choose => {}
        }
        matches
    }
}

fn constant_scope(action: &Action) -> Option<usize> {
    action
        .command
        .as_ref()?
        .arguments
        .as_ref()?
        .first()?
        .get("action")?
        .as_str()?
        .strip_prefix("constant_scope_")?
        .parse()
        .ok()
}

pub(crate) fn is_refactoring(action: &Action) -> bool {
    action.is_supported()
        && action
            .kind
            .as_deref()
            .is_some_and(|kind| kind.starts_with("refactor."))
}

pub(crate) const MOVE_FILE_TITLE: &str = "Move File…";
pub(crate) const COPY_FILE_TITLE: &str = "Copy File…";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_move_family_matches_both_move_kinds_and_owns_the_ninth_bit() {
        assert_eq!(Family::ALL.last(), Some(&Family::Move));
        assert_eq!(Family::Move.bit(), 1 << 8);
        assert_eq!(Family::Move.id(), ActionId::MoveSymbol);
        for kind in [
            "refactor.move.file",
            "refactor.move.newFile",
            "refactor.extract.function",
        ] {
            let action = Action {
                title: kind.to_owned(),
                kind: Some(kind.to_owned()),
                preferred: false,
                edit: None,
                command: None,
                raw: json!({}).into(),
            };
            assert_eq!(
                Family::Move.matches(&action),
                kind.starts_with("refactor.move.")
            );
        }
    }
}
