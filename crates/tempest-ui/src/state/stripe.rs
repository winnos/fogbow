//! Tool-window layout state; the retained tree owns its independent expansion state.
use super::{
    actions::ActionId,
    focus::{FocusRegion, FocusState},
};

pub struct ProjectPanel {
    pub visible: bool,
    pub width: f32,
}
impl ProjectPanel {
    pub fn new(width: f32) -> Self {
        Self {
            visible: true,
            width,
        }
    }
    pub fn toggle(&mut self, focus: &mut FocusState) {
        self.visible = !self.visible;
        if !self.visible && focus.owns(FocusRegion::Tree) {
            focus.set(FocusRegion::Editor);
        }
    }
}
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
    fn toggle_project_retains_its_previous_width() {
        let mut panel = ProjectPanel::new(333.);
        let mut focus = FocusState::default();
        panel.toggle(&mut focus);
        assert!(!panel.visible);
        panel.toggle(&mut focus);
        assert!(panel.visible);
        assert_eq!(panel.width, 333.);
    }
    #[test]
    fn hiding_the_focused_tree_moves_focus_to_the_editor() {
        let mut panel = ProjectPanel::new(248.);
        let mut focus = FocusState::default();
        panel.toggle(&mut focus);
        assert!(focus.owns(FocusRegion::Editor));
        panel.toggle(&mut focus);
        assert!(focus.owns(FocusRegion::Editor));
    }
    #[test]
    fn stripe_has_nine_buttons_in_two_groups_and_seven_are_live() {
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
                ActionId::Problems,
                ActionId::Terminal,
                ActionId::Run,
                ActionId::Debug,
                ActionId::NpmScripts,
                ActionId::Services,
            ]
        );
    }
}
