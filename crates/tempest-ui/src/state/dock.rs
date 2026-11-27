//! Layout and focus rules shared by the bottom tool windows.
use super::{
    actions::ActionId,
    focus::{FocusRegion, FocusState},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolWindowId {
    Terminal,
    Run,
    NpmScripts,
    Services,
    Commit,
    Find,
    Debug,
    Tests,
    RefactorPreview,
    Problems,
}

pub struct ToolWindowSpec {
    pub id: ToolWindowId,
    pub action: ActionId,
    pub title: &'static str,
    pub target: &'static str,
    pub empty: &'static str,
}

pub const TOOL_WINDOWS: &[ToolWindowSpec] = &[
    ToolWindowSpec {
        id: ToolWindowId::Terminal,
        action: ActionId::Terminal,
        title: "Terminal",
        target: "dock-tab-terminal",
        empty: "No terminal sessions",
    },
    ToolWindowSpec {
        id: ToolWindowId::Run,
        action: ActionId::Run,
        title: "Run",
        target: "dock-tab-run",
        empty: "No runs yet",
    },
    ToolWindowSpec {
        id: ToolWindowId::NpmScripts,
        action: ActionId::NpmScripts,
        title: "npm Scripts",
        target: "dock-tab-npm-scripts",
        empty: "No npm scripts found",
    },
    ToolWindowSpec {
        id: ToolWindowId::Services,
        action: ActionId::Services,
        title: "Services",
        target: "dock-tab-services",
        empty: "No runs yet",
    },
    ToolWindowSpec {
        id: ToolWindowId::Commit,
        action: ActionId::Commit,
        title: "Commit",
        target: "dock-tab-commit",
        empty: "No Git repository",
    },
    ToolWindowSpec {
        id: ToolWindowId::Find,
        action: ActionId::FindToolWindow,
        title: "Find",
        target: "dock-tab-find",
        empty: "No searches yet",
    },
    ToolWindowSpec {
        id: ToolWindowId::Debug,
        action: ActionId::Debug,
        title: "Debug",
        target: "dock-tab-debug",
        empty: "No debug session",
    },
    ToolWindowSpec {
        id: ToolWindowId::Tests,
        action: ActionId::Tests,
        title: "Tests",
        target: "dock-tab-tests",
        empty: "No test results",
    },
    ToolWindowSpec {
        id: ToolWindowId::RefactorPreview,
        action: ActionId::RefactorPreview,
        title: "Refactor Preview",
        target: "dock-tab-refactor-preview",
        empty: "No refactoring pending",
    },
    ToolWindowSpec {
        id: ToolWindowId::Problems,
        action: ActionId::Problems,
        title: "Problems",
        target: "dock-tab-problems",
        empty: "No problems found",
    },
];

pub struct Limits {
    pub min: f32,
    pub editor_min: f32,
}

impl Limits {
    pub fn clamp(self, height: f32, body: f32) -> f32 {
        // Keep the editor's space when the viewport cannot fit both minimums.
        let max = (body - self.editor_min).max(0.);
        height.clamp(self.min.min(max), max)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub visible: bool,
    pub height: f32,
    pub active: ToolWindowId,
}

pub struct Dock {
    pub visible: bool,
    pub height: f32,
    pub active: ToolWindowId,
}

impl Dock {
    pub fn new(height: f32) -> Self {
        Self {
            visible: false,
            height,
            active: ToolWindowId::Terminal,
        }
    }

    pub fn toggle(&mut self, id: ToolWindowId, focus: &mut FocusState) {
        if self.visible && self.active == id && focus.owns(FocusRegion::Dock) {
            self.hide(focus);
        } else {
            self.visible = true;
            self.active = id;
            focus.set(FocusRegion::Dock);
        }
    }

    pub fn hide(&mut self, focus: &mut FocusState) {
        self.visible = false;
        if focus.owns(FocusRegion::Dock) {
            focus.set(FocusRegion::Editor);
        }
    }

    pub fn resize(&mut self, height: f32, body: f32, limits: Limits) {
        self.height = limits.clamp(height, body);
    }

    pub fn layout(&self) -> Layout {
        Layout {
            visible: self.visible,
            height: self.height,
            active: self.active,
        }
    }

    pub fn restore(&mut self, layout: Layout) {
        self.visible = layout.visible;
        self.height = layout.height;
        self.active = layout.active;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        min: 160.,
        editor_min: 200.,
    };

    #[test]
    fn toggle_shows_activates_and_focuses_a_hidden_dock() {
        let mut dock = Dock::new(304.);
        let mut focus = FocusState::default();
        assert!(!dock.visible);
        assert_eq!(dock.active, ToolWindowId::Terminal);
        dock.toggle(ToolWindowId::Run, &mut focus);
        assert!(dock.visible);
        assert_eq!(dock.active, ToolWindowId::Run);
        assert!(focus.owns(FocusRegion::Dock));
    }

    #[test]
    fn toggle_on_the_focused_active_tab_hides_and_returns_focus_to_the_editor() {
        let mut dock = Dock::new(304.);
        let mut focus = FocusState::default();
        dock.toggle(ToolWindowId::Terminal, &mut focus);
        dock.toggle(ToolWindowId::Terminal, &mut focus);
        assert!(!dock.visible);
        assert!(focus.owns(FocusRegion::Editor));
    }

    #[test]
    fn toggle_focuses_a_visible_unfocused_tab() {
        let mut dock = Dock::new(304.);
        let mut focus = FocusState::default();
        dock.toggle(ToolWindowId::Run, &mut focus);
        focus.set(FocusRegion::Find);
        dock.toggle(ToolWindowId::Run, &mut focus);
        assert!(dock.visible);
        assert_eq!(dock.active, ToolWindowId::Run);
        assert!(focus.owns(FocusRegion::Dock));
    }

    #[test]
    fn toggle_switches_to_another_tab_and_focuses_it() {
        let mut dock = Dock::new(304.);
        let mut focus = FocusState::default();
        dock.toggle(ToolWindowId::Terminal, &mut focus);
        dock.toggle(ToolWindowId::Run, &mut focus);
        assert!(dock.visible);
        assert_eq!(dock.active, ToolWindowId::Run);
        assert!(focus.owns(FocusRegion::Dock));
    }

    #[test]
    fn hide_returns_focus_only_when_the_dock_owned_it() {
        let mut dock = Dock::new(304.);
        let mut focus = FocusState::default();
        dock.toggle(ToolWindowId::Terminal, &mut focus);
        dock.hide(&mut focus);
        assert!(!dock.visible);
        assert!(focus.owns(FocusRegion::Editor));
        dock.toggle(ToolWindowId::Terminal, &mut focus);
        focus.set(FocusRegion::Find);
        dock.hide(&mut focus);
        assert!(!dock.visible);
        assert!(focus.owns(FocusRegion::Find));
    }

    #[test]
    fn resize_clamps_between_the_minimum_and_the_editor_minimum() {
        let mut dock = Dock::new(304.);
        dock.resize(10., 600., LIMITS);
        assert_eq!(dock.height, 160.);
        dock.resize(250., 600., LIMITS);
        assert_eq!(dock.height, 250.);
        dock.resize(900., 600., LIMITS);
        assert_eq!(dock.height, 400.);
    }

    #[test]
    fn a_smaller_window_reclamps_the_height() {
        let mut dock = Dock::new(304.);
        dock.resize(dock.height, 450., LIMITS);
        assert_eq!(dock.height, 250.);
        dock.resize(dock.height, 320., LIMITS);
        assert_eq!(dock.height, 120.);
        dock.resize(dock.height, 180., LIMITS);
        assert_eq!(dock.height, 0.);
    }

    #[test]
    fn layout_round_trips_through_restore() {
        let mut dock = Dock::new(304.);
        let mut focus = FocusState::default();
        dock.toggle(ToolWindowId::Run, &mut focus);
        dock.resize(220., 600., LIMITS);
        let mut restored = Dock::new(304.);
        restored.restore(dock.layout());
        assert_eq!(restored.layout(), dock.layout());
    }

    #[test]
    fn every_tool_window_names_a_distinct_action_and_target() {
        assert_eq!(TOOL_WINDOWS.len(), 10);
        for (index, spec) in TOOL_WINDOWS.iter().enumerate() {
            assert!(!spec.target.is_empty());
            for earlier in &TOOL_WINDOWS[..index] {
                assert_ne!(spec.id, earlier.id);
                assert_ne!(spec.action, earlier.action);
                assert_ne!(spec.target, earlier.target);
            }
        }
    }
}
