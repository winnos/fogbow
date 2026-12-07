//! Tool window stripe buttons.
use super::{
    actions::ActionId,
    dock::{Side, ToolWindowId, ToolWindowSpec},
};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Top,
    Bottom,
}

impl Group {
    fn side(self) -> Side {
        match self {
            Self::Top => Side::Left,
            Self::Bottom => Side::Bottom,
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub struct Button {
    pub action: ActionId,
    pub icon: &'static str,
    pub target: &'static str,
    pub group: Group,
}
pub const BUTTONS: &[Button] = &[
    Button {
        action: ActionId::Project,
        icon: "icons/folder-tree.svg",
        target: "stripe-project",
        group: Group::Top,
    },
    Button {
        action: ActionId::Structure,
        icon: "icons/list-tree.svg",
        target: "stripe-structure",
        group: Group::Top,
    },
    Button {
        action: ActionId::Git,
        icon: "icons/git-branch.svg",
        target: "stripe-git",
        group: Group::Top,
    },
    Button {
        action: ActionId::Terminal,
        icon: "icons/square-terminal.svg",
        target: "stripe-terminal",
        group: Group::Bottom,
    },
    Button {
        action: ActionId::Run,
        icon: "icons/play.svg",
        target: "stripe-run",
        group: Group::Bottom,
    },
    Button {
        action: ActionId::Debug,
        icon: "icons/bug.svg",
        target: "stripe-debug",
        group: Group::Bottom,
    },
    Button {
        action: ActionId::NpmScripts,
        icon: "icons/package.svg",
        target: "stripe-npm-scripts",
        group: Group::Bottom,
    },
    Button {
        action: ActionId::Services,
        icon: "icons/layers.svg",
        target: "stripe-services",
        group: Group::Bottom,
    },
    Button {
        action: ActionId::FindToolWindow,
        icon: "icons/search.svg",
        target: "stripe-find",
        group: Group::Bottom,
    },
    Button {
        action: ActionId::Commit,
        icon: "icons/git-commit-horizontal.svg",
        target: "stripe-commit",
        group: Group::Bottom,
    },
    Button {
        action: ActionId::Tests,
        icon: "icons/flask-conical.svg",
        target: "stripe-tests",
        group: Group::Bottom,
    },
    Button {
        action: ActionId::RefactorPreview,
        icon: "icons/file-code.svg",
        target: "stripe-refactor-preview",
        group: Group::Bottom,
    },
    Button {
        action: ActionId::Problems,
        icon: "icons/circle-exclamation-point.svg",
        target: "stripe-problems",
        group: Group::Bottom,
    },
    Button {
        action: ActionId::CallHierarchyWindow,
        icon: "icons/network.svg",
        target: "stripe-call-hierarchy",
        group: Group::Bottom,
    },
    Button {
        action: ActionId::Bookmarks,
        icon: "icons/bookmark.svg",
        target: "stripe-bookmarks",
        group: Group::Bottom,
    },
    Button {
        action: ActionId::TodoWindow,
        icon: "icons/list-todo.svg",
        target: "stripe-todo",
        group: Group::Bottom,
    },
];

pub(crate) fn tool_window_icon(spec: &ToolWindowSpec) -> Option<&'static str> {
    BUTTONS
        .iter()
        .find(|button| button.action == spec.action)
        .map(|button| button.icon)
        .or((spec.id == ToolWindowId::Coverage).then_some("icons/shield-check.svg"))
        .or((spec.id == ToolWindowId::AgentChat).then_some("icons/bot.svg"))
}

pub(crate) struct Entry<'a> {
    pub button: &'a Button,
    pub window: Option<ToolWindowId>,
}

/// Sides are provided in registry order, one per window.
pub(crate) fn entries<'a>(
    windows: &[ToolWindowSpec],
    buttons: &'a [Button],
    sides: &[Side],
    side: Side,
    available: impl Fn(ToolWindowId) -> bool,
) -> Vec<Entry<'a>> {
    let live = windows
        .iter()
        .zip(sides)
        .filter(|(spec, placement)| **placement == side && available(spec.id))
        .filter_map(|(spec, _)| {
            let button = buttons.iter().find(|button| button.action == spec.action)?;
            Some(Entry {
                button,
                window: Some(spec.id),
            })
        });
    let placeholders = buttons
        .iter()
        .filter(|button| {
            button.group.side() == side && !windows.iter().any(|spec| spec.action == button.action)
        })
        .map(|button| Entry {
            button,
            window: None,
        });
    live.chain(placeholders).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::dock::{Docks, TOOL_WINDOWS};

    #[test]
    fn each_registered_window_with_a_button_appears_once_on_its_side() {
        let docks = Docks::new(248., 304.);
        let sides: Vec<_> = TOOL_WINDOWS
            .iter()
            .map(|spec| docks.side_of(spec.id))
            .collect();
        for side in Side::ALL {
            let group = entries(TOOL_WINDOWS, BUTTONS, &sides, side, |_| true);
            let actual: Vec<_> = group.iter().filter_map(|entry| entry.window).collect();
            let expected: Vec<_> = TOOL_WINDOWS
                .iter()
                .filter(|spec| {
                    docks.side_of(spec.id) == side
                        && BUTTONS.iter().any(|button| button.action == spec.action)
                })
                .map(|spec| spec.id)
                .collect();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn an_action_without_a_tool_window_stays_a_disabled_placeholder() {
        let group = entries(&[], BUTTONS, &[], Side::Left, |_| true);
        let git = group
            .iter()
            .find(|entry| entry.button.action == ActionId::Git)
            .unwrap();
        assert_eq!(git.button.target, "stripe-git");
        assert_eq!(git.window, None);
    }

    #[test]
    fn a_placeholder_disappears_once_its_window_is_registered() {
        let windows = [ToolWindowSpec {
            id: ToolWindowId::Run,
            action: ActionId::Structure,
            title: "Structure",
            target: "dock-tab-structure",
            empty: "No structure",
        }];
        let sides = [Side::Right];
        let left = entries(&windows, BUTTONS, &sides, Side::Left, |_| true);
        assert!(
            !left
                .iter()
                .any(|entry| entry.button.action == ActionId::Structure)
        );
        let right = entries(&windows, BUTTONS, &sides, Side::Right, |_| true);
        assert_eq!(
            right
                .iter()
                .map(|entry| (entry.button.action, entry.window))
                .collect::<Vec<_>>(),
            [(ActionId::Structure, Some(ToolWindowId::Run))],
        );
        assert!(entries(&windows, BUTTONS, &sides, Side::Right, |_| false).is_empty());
    }

    #[test]
    fn a_window_without_a_button_is_tab_only() {
        let windows = [ToolWindowSpec {
            id: ToolWindowId::Run,
            action: ActionId::Run,
            title: "Run",
            target: "dock-tab-run",
            empty: "No runs yet",
        }];
        let sides = [Side::Bottom];
        assert!(entries(&windows, &[], &sides, Side::Bottom, |_| true).is_empty());
    }
}
