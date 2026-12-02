//! Action order and keyboard accelerators for the VCS Operations popup.
use super::{
    actions::{ActionContext, ActionId},
    popup,
};

pub const ROWS: [ActionId; 9] = [
    ActionId::Commit,
    ActionId::Push,
    ActionId::Pull,
    ActionId::UpdateProject,
    ActionId::Branches,
    ActionId::StashChanges,
    ActionId::GitShowHistory,
    ActionId::Annotate,
    ActionId::RollbackHunk,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub number: u8,
    pub action: ActionId,
    pub label: String,
    pub shortcut: Option<String>,
    pub enabled: bool,
}

impl Item {
    pub fn popup_item(&self) -> popup::Item {
        popup::Item {
            text: self.label.clone(),
            enabled: self.enabled,
        }
    }
}

pub fn items(context: &ActionContext, annotations_on: bool) -> Vec<Item> {
    ROWS.into_iter()
        .enumerate()
        .map(|(index, action)| {
            let spec = action.spec();
            let label = if action == ActionId::Annotate && annotations_on {
                "Close Annotations"
            } else {
                spec.context_title.unwrap_or(spec.title)
            };
            Item {
                number: index as u8 + 1,
                action,
                label: label.into(),
                shortcut: spec.shortcut.map(|shortcut| shortcut.text()),
                enabled: spec.enabled(context, true),
            }
        })
        .collect()
}

pub fn digit(key: &str, query_empty: bool, composing: bool) -> Option<usize> {
    match key.as_bytes() {
        [digit @ b'1'..=b'9'] if query_empty && !composing => Some(usize::from(digit - b'1')),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ActionId::*;

    #[test]
    fn the_popup_lists_nine_rows_in_request_order() {
        assert_eq!(
            items(&ActionContext::default(), false)
                .into_iter()
                .map(|item| (item.number, item.action))
                .collect::<Vec<_>>(),
            [
                (1, Commit),
                (2, Push),
                (3, Pull),
                (4, UpdateProject),
                (5, Branches),
                (6, StashChanges),
                (7, GitShowHistory),
                (8, Annotate),
                (9, RollbackHunk),
            ],
        );
    }

    #[test]
    fn rows_take_their_enabled_state_from_the_action_predicates() {
        let mut context = ActionContext {
            git_repo: true,
            has_active_tab: true,
            ..Default::default()
        };
        let ready = items(&context, false);
        assert!(ready[2].enabled);
        assert!(!ready[8].enabled);
        context.git_busy = true;
        context.git_change_at_caret = true;
        let busy = items(&context, false);
        assert!(!busy[2].enabled);
        assert!(busy[8].enabled);
    }

    #[test]
    fn the_annotate_row_reads_close_annotations_while_on() {
        let context = ActionContext::default();
        assert_eq!(items(&context, false)[7].label, Annotate.spec().title);
        assert_eq!(items(&context, true)[7].label, "Close Annotations");
    }

    #[test]
    fn a_digit_runs_a_row_only_while_the_query_is_empty_and_nothing_is_composing() {
        assert_eq!(digit("1", true, false), Some(0));
        assert_eq!(digit("9", true, false), Some(8));
        assert_eq!(digit("0", true, false), None);
        assert_eq!(digit("2", false, false), None);
        assert_eq!(digit("2", true, true), None);
    }

    #[test]
    fn numbers_are_not_part_of_the_filter_text() {
        let mut popup = popup::Popup::new(
            items(&ActionContext::default(), false)
                .iter()
                .map(Item::popup_item)
                .collect(),
            ROWS.len(),
        );
        popup.filter("3");
        assert_eq!(popup.state(), popup::ListState::NoResults);
    }
}
