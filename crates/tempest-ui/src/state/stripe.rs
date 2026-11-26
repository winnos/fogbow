//! Tool window stripe buttons.
use super::actions::ActionId;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Top,
    Bottom,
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
        action: ActionId::Problems,
        icon: "icons/circle-exclamation-point.svg",
        target: "stripe-problems",
        group: Group::Bottom,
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
];
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stripe_has_nine_buttons_in_two_groups_and_six_are_live() {
        assert_eq!(
            BUTTONS.iter().map(|b| b.action).collect::<Vec<_>>(),
            [
                ActionId::Project,
                ActionId::Structure,
                ActionId::Git,
                ActionId::Problems,
                ActionId::Terminal,
                ActionId::Run,
                ActionId::Debug,
                ActionId::NpmScripts,
                ActionId::Services,
            ]
        );
        assert_eq!(BUTTONS.iter().filter(|b| b.group == Group::Top).count(), 3);
        assert_eq!(
            BUTTONS.iter().filter(|b| b.group == Group::Bottom).count(),
            6
        );
        assert_eq!(
            BUTTONS
                .iter()
                .filter(|b| b.action.spec().is_built())
                .map(|b| b.action)
                .collect::<Vec<_>>(),
            [
                ActionId::Project,
                ActionId::Terminal,
                ActionId::Run,
                ActionId::Debug,
                ActionId::NpmScripts,
                ActionId::Services,
            ]
        );
    }
}
