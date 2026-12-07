//! Layout and focus rules shared by the tool window host.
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
    Project,
    RefactorPreview,
    Problems,
    Structure,
    CallHierarchy,
    Git,
    Coverage,
    Bookmarks,
    Todo,
    AgentChat,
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
        id: ToolWindowId::Project,
        action: ActionId::Project,
        title: "Project",
        target: "dock-tab-project",
        empty: "No project open",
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
    ToolWindowSpec {
        id: ToolWindowId::Structure,
        action: ActionId::Structure,
        title: "Structure",
        target: "dock-tab-structure",
        empty: "No structure for this file",
    },
    ToolWindowSpec {
        id: ToolWindowId::CallHierarchy,
        action: ActionId::CallHierarchyWindow,
        title: "Call Hierarchy",
        target: "dock-tab-call-hierarchy",
        empty: "Press ⌃⌥H on a symbol to see its callers",
    },
    ToolWindowSpec {
        id: ToolWindowId::Git,
        action: ActionId::Git,
        title: "Git",
        target: "dock-tab-git",
        empty: "No Git repository",
    },
    ToolWindowSpec {
        id: ToolWindowId::Coverage,
        action: ActionId::Coverage,
        title: "Coverage",
        target: "dock-tab-coverage",
        empty: "Run tests with coverage to see results",
    },
    ToolWindowSpec {
        id: ToolWindowId::Bookmarks,
        action: ActionId::Bookmarks,
        title: "Bookmarks",
        target: "dock-tab-bookmarks",
        empty: "No bookmarks",
    },
    ToolWindowSpec {
        id: ToolWindowId::Todo,
        action: ActionId::TodoWindow,
        title: "TODO",
        target: "dock-tab-todo",
        empty: "No TODO items",
    },
    ToolWindowSpec {
        id: ToolWindowId::AgentChat,
        action: ActionId::AgentChat,
        title: "Agent Chat",
        target: "dock-tab-agent-chat",
        empty: "No conversation yet",
    },
];

#[derive(Clone, Copy)]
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
    visible: bool,
    height: f32,
    active: ToolWindowId,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Bottom,
}

impl Side {
    pub const ALL: [Self; 3] = [Self::Left, Self::Right, Self::Bottom];

    pub(super) fn index(self) -> usize {
        self as usize
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Bottom => "bottom",
        }
    }

    fn opposite(self) -> Option<Self> {
        match self {
            Self::Left => Some(Self::Right),
            Self::Right => Some(Self::Left),
            Self::Bottom => None,
        }
    }
}

const DEFAULT_SIDES: &[(ToolWindowId, Side)] = &[
    (ToolWindowId::Project, Side::Left),
    (ToolWindowId::NpmScripts, Side::Right),
    (ToolWindowId::Structure, Side::Left),
    (ToolWindowId::Coverage, Side::Right),
    (ToolWindowId::AgentChat, Side::Right),
];

#[derive(Clone, Debug, PartialEq)]
pub struct DocksLayout {
    pub(super) sides: [SideLayout; 3],
    pub(super) placements: Vec<(ToolWindowId, Side)>,
    pub(super) maximized: bool,
    pub(crate) view_mode: super::view_mode::ViewMode,
    pub(crate) view_full_screen: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SideLayout {
    pub(super) visible: bool,
    pub(super) extent: f32,
    pub(super) default_extent: bool,
    pub(super) active: Option<ToolWindowId>,
    pub(super) preserve_unknown_active: bool,
}

pub struct Docks {
    sides: [Dock; 3],
    default_extents: [bool; 3],
    agent_chat_width: f32,
    placements: Vec<(ToolWindowId, Side)>,
    preserve_unknown_active: [bool; 3],
    focused: Side,
    maximized: bool,
    hidden_sides: Option<[bool; 3]>,
    preview_opened: Option<Side>,
    previous: [Option<ToolWindowId>; 3],
    last_window: Option<ToolWindowId>,
    last_run_window: Option<ToolWindowId>,
}

impl Docks {
    pub fn new(side_width: f32, bottom_height: f32) -> Self {
        let mut project = Dock::new(side_width);
        project.active = ToolWindowId::Project;
        project.visible = true;
        Self {
            sides: [project, Dock::new(side_width), Dock::new(bottom_height)],
            default_extents: [true, true, false],
            agent_chat_width: side_width,
            placements: Vec::new(),
            preserve_unknown_active: [false; 3],
            focused: Side::Bottom,
            maximized: false,
            hidden_sides: None,
            preview_opened: None,
            previous: [None; 3],
            last_window: None,
            last_run_window: None,
        }
    }

    pub(crate) fn with_agent_chat_width(mut self, width: f32) -> Self {
        self.agent_chat_width = width;
        self
    }

    pub(super) fn default_side(id: ToolWindowId) -> Side {
        DEFAULT_SIDES
            .iter()
            .find_map(|&(window, side)| (id == window).then_some(side))
            .unwrap_or(Side::Bottom)
    }

    pub fn side_of(&self, id: ToolWindowId) -> Side {
        self.placements
            .iter()
            .find_map(|&(window, side)| (id == window).then_some(side))
            .unwrap_or_else(|| Self::default_side(id))
    }

    pub fn active_on(&self, side: Side) -> Option<ToolWindowId> {
        let id = self.sides[side.index()].active;
        (self.side_of(id) == side).then_some(id)
    }

    pub fn visible_on(&self, side: Side) -> bool {
        self.sides[side.index()].visible
    }

    pub fn any_visible(&self) -> bool {
        Side::ALL.into_iter().any(|side| self.visible_on(side))
    }

    pub fn maximized(&self) -> bool {
        self.maximized
    }

    pub fn toggle_maximized(&mut self) {
        self.set_maximized(!self.maximized);
    }

    pub fn set_maximized(&mut self, maximized: bool) {
        self.preview_opened = None;
        self.maximized = maximized && self.visible_on(Side::Bottom);
    }

    pub fn extent(&self, side: Side) -> f32 {
        if side != Side::Bottom
            && self.default_extents[side.index()]
            && self.active_on(side) == Some(ToolWindowId::AgentChat)
        {
            return self.agent_chat_width;
        }
        self.sides[side.index()].height
    }

    /// The viewport width is the space inside the stripes.
    pub fn drawn_extent(&self, id: ToolWindowId, viewport: f32, limits: Limits) -> f32 {
        let viewport = viewport.max(0.);
        let side = self.side_of(id);
        let Some(other) = side.opposite() else {
            return viewport;
        };
        if !self.visible_on(other) {
            return limits.clamp(self.extent(side), viewport);
        }
        let budget = (viewport - limits.editor_min).max(0.);
        let base = limits.min.min(budget / 2.);
        let extra = (self.extent(side) - base).max(0.);
        let other_extra = (self.extent(other) - base).max(0.);
        let free = budget - 2. * base;
        if extra + other_extra > free {
            base + free * (extra / (extra + other_extra))
        } else {
            base + extra
        }
    }

    pub fn showing(&self, id: ToolWindowId) -> bool {
        let side = self.side_of(id);
        (side == Side::Bottom || !self.maximized)
            && self.visible_on(side)
            && self.active_on(side) == Some(id)
    }

    pub fn focus_side(&mut self, side: Side) {
        self.focused = side;
        if let Some(id) = self.active_on(side).filter(|&id| self.showing(id)) {
            self.last_window = Some(id);
            if matches!(id, ToolWindowId::Run | ToolWindowId::Services) {
                self.last_run_window = Some(id);
            }
        }
    }

    pub fn last_window(&self) -> Option<ToolWindowId> {
        self.last_window
    }

    pub fn last_run_window(&self) -> Option<ToolWindowId> {
        self.last_run_window
    }

    pub fn focused_side(&self, focus: &FocusState) -> Option<Side> {
        match focus.owner() {
            FocusRegion::Dock => Some(self.focused),
            FocusRegion::Tree if self.showing(ToolWindowId::Project) => {
                Some(self.side_of(ToolWindowId::Project))
            }
            _ => None,
        }
    }

    /// Activate a window and return whether the persisted layout changed.
    pub fn show(
        &mut self,
        id: ToolWindowId,
        focus: &mut FocusState,
        available: impl Fn(ToolWindowId) -> bool,
    ) -> bool {
        if !available(id) {
            return false;
        }
        let changed = !self.showing(id);
        let side = self.side_of(id);
        if side != Side::Bottom {
            self.maximized = false;
        }
        if id != ToolWindowId::RefactorPreview && self.preview_opened == Some(side) {
            self.preview_opened = None;
        }
        let active = self.active_on(side);
        if active != Some(id) {
            self.previous[side.index()] = active;
        }
        let replaced_unknown_active =
            std::mem::take(&mut self.preserve_unknown_active[side.index()]);
        let dock = &mut self.sides[side.index()];
        dock.visible = true;
        dock.active = id;
        self.focus_side(side);
        focus.set(if id == ToolWindowId::Project {
            FocusRegion::Tree
        } else {
            FocusRegion::Dock
        });
        changed || replaced_unknown_active
    }

    pub fn toggle(
        &mut self,
        id: ToolWindowId,
        focus: &mut FocusState,
        available: impl Fn(ToolWindowId) -> bool,
    ) {
        let side = self.side_of(id);
        if self.showing(id)
            && (id == ToolWindowId::Project || self.focused_side(focus) == Some(side))
        {
            self.hide(side, focus);
        } else {
            self.show(id, focus, available);
        }
    }

    pub fn hide_focused(&mut self, focus: &mut FocusState) {
        self.hide(self.focused_side(focus).unwrap_or(Side::Bottom), focus);
    }

    pub fn hide(&mut self, side: Side, focus: &mut FocusState) {
        let owned_focus = self.focused_side(focus) == Some(side);
        self.sides[side.index()].visible = false;
        if side == Side::Bottom {
            self.maximized = false;
        }
        if owned_focus {
            focus.set(FocusRegion::Editor);
        }
    }

    pub fn record_preview_open(&mut self) {
        let side = self.side_of(ToolWindowId::RefactorPreview);
        self.preview_opened = (!self.visible_on(side)).then_some(side);
    }

    pub fn close_preview(
        &mut self,
        focus: &mut FocusState,
        available: impl Fn(ToolWindowId) -> bool,
    ) {
        let preview = ToolWindowId::RefactorPreview;
        let side = self.side_of(preview);
        let opened_side = self.preview_opened.take() == Some(side);
        if self.active_on(side) != Some(preview) {
            return;
        }
        let available = |id| id != preview && available(id);
        let next = self.previous[side.index()]
            .take()
            .filter(|&id| self.side_of(id) == side && available(id))
            .or_else(|| self.side_layout(side, &available).active);
        if opened_side || next.is_none() {
            self.hide(side, focus);
        } else if self.focused_side(focus) == Some(side) {
            focus.set(FocusRegion::Editor);
        }
        self.sides[side.index()].active = next.unwrap_or(ToolWindowId::Terminal);
    }

    pub fn can_toggle_all(&self) -> bool {
        self.any_visible() || self.hidden_sides.is_some()
    }

    pub fn toggle_all(&mut self, focus: &mut FocusState, available: impl Fn(ToolWindowId) -> bool) {
        if self.any_visible() {
            self.hidden_sides = Some(Side::ALL.map(|side| self.visible_on(side)));
            for side in Side::ALL {
                self.hide(side, focus);
            }
        } else if let Some(hidden) = self.hidden_sides.take() {
            for (side, visible) in Side::ALL.into_iter().zip(hidden) {
                let mut layout = self.side_layout(side, &available);
                layout.visible = visible && layout.active.is_some();
                self.restore_side(side, layout);
            }
        }
    }

    pub fn resize(&mut self, side: Side, extent: f32, body: f32, limits: Limits) {
        let body = match side.opposite().filter(|&other| self.visible_on(other)) {
            Some(other) => {
                let id = self
                    .active_on(other)
                    .expect("a visible dock has an active window");
                body - self.drawn_extent(id, body, limits)
            }
            None => body,
        };
        let previous = self.extent(side);
        if limits.clamp(extent, body) != previous {
            self.sides[side.index()].resize(extent, body, limits);
            self.default_extents[side.index()] = false;
        }
    }

    pub fn move_to(
        &mut self,
        id: ToolWindowId,
        side: Side,
        focus: &mut FocusState,
        available: impl Fn(ToolWindowId) -> bool,
    ) {
        let source = self.side_of(id);
        if source == side || !available(id) {
            return;
        }
        if id == ToolWindowId::RefactorPreview {
            self.preview_opened = None;
        }
        let was_active = self.active_on(source) == Some(id);
        self.placements.retain(|&(window, _)| window != id);
        if side != Self::default_side(id) {
            self.placements.push((id, side));
        }
        if was_active {
            self.preserve_unknown_active[source.index()] = false;
            let layout = self.side_layout(source, &available);
            self.restore_side(source, layout);
        }
        self.show(id, focus, available);
    }

    fn side_layout(&self, side: Side, available: &impl Fn(ToolWindowId) -> bool) -> SideLayout {
        let active = self
            .active_on(side)
            .filter(|&id| available(id))
            .or_else(|| {
                TOOL_WINDOWS
                    .iter()
                    .map(|spec| spec.id)
                    .find(|&id| self.side_of(id) == side && available(id))
            });
        SideLayout {
            active,
            visible: active.is_some() && self.visible_on(side),
            extent: self.sides[side.index()].height,
            default_extent: self.default_extents[side.index()],
            preserve_unknown_active: self.preserve_unknown_active[side.index()],
        }
    }

    fn restore_side(&mut self, side: Side, layout: SideLayout) {
        self.preserve_unknown_active[side.index()] = layout.preserve_unknown_active;
        self.default_extents[side.index()] = layout.default_extent;
        self.sides[side.index()].restore(Layout {
            visible: layout.visible,
            height: layout.extent,
            active: layout.active.unwrap_or(ToolWindowId::Terminal),
        });
    }

    pub fn layout(&self, available: impl Fn(ToolWindowId) -> bool) -> DocksLayout {
        DocksLayout {
            sides: Side::ALL.map(|side| self.side_layout(side, &available)),
            placements: TOOL_WINDOWS
                .iter()
                .filter_map(|spec| {
                    let side = self.side_of(spec.id);
                    (side != Self::default_side(spec.id)).then_some((spec.id, side))
                })
                .collect(),
            maximized: self.maximized,
            view_mode: Default::default(),
            view_full_screen: false,
        }
    }

    pub fn restore(&mut self, layout: DocksLayout, available: impl Fn(ToolWindowId) -> bool) {
        self.placements = layout.placements;
        self.previous = [None; 3];
        for side in Side::ALL {
            self.restore_side(side, layout.sides[side.index()]);
            let layout = self.side_layout(side, &available);
            self.restore_side(side, layout);
        }
        self.set_maximized(layout.maximized);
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
        assert_eq!(TOOL_WINDOWS.len(), 18);
        for (index, spec) in TOOL_WINDOWS.iter().enumerate() {
            assert!(!spec.target.is_empty());
            for earlier in &TOOL_WINDOWS[..index] {
                assert_ne!(spec.id, earlier.id);
                assert_ne!(spec.action, earlier.action);
                assert_ne!(spec.target, earlier.target);
            }
        }
    }

    #[test]
    fn a_window_is_showing_only_when_its_side_is_visible_and_it_is_active() {
        let mut docks = Docks::new(248., 304.);
        let mut focus = FocusState::default();
        assert!(!docks.showing(ToolWindowId::Terminal));
        docks.show(ToolWindowId::Run, &mut focus, |_| true);
        assert!(docks.showing(ToolWindowId::Run));
        assert!(!docks.showing(ToolWindowId::Terminal));
        docks.hide_focused(&mut focus);
        assert!(!docks.showing(ToolWindowId::Run));
    }

    #[test]
    fn toggling_the_focused_showing_window_hides_its_side() {
        let mut docks = Docks::new(248., 304.);
        let mut focus = FocusState::default();
        docks.toggle(ToolWindowId::Run, &mut focus, |_| true);
        assert!(docks.showing(ToolWindowId::Run));
        docks.toggle(ToolWindowId::Run, &mut focus, |_| true);
        assert!(!docks.showing(ToolWindowId::Run));
        assert!(focus.owns(FocusRegion::Editor));
    }

    #[test]
    fn closing_a_transient_window_restores_the_previous_tab() {
        let mut docks = Docks::new(248., 304.);
        let mut focus = FocusState::default();
        docks.show(ToolWindowId::Problems, &mut focus, |_| true);
        docks.show(ToolWindowId::RefactorPreview, &mut focus, |_| true);
        docks.close_preview(&mut focus, |_| true);
        assert_eq!(
            (
                docks.visible_on(Side::Bottom),
                docks.active_on(Side::Bottom)
            ),
            (true, Some(ToolWindowId::Problems)),
        );
        assert!(docks.showing(ToolWindowId::Problems));
        assert!(focus.owns(FocusRegion::Editor));
    }

    #[test]
    fn maximizing_a_preview_keeps_the_dock_open_on_close() {
        let mut docks = Docks::new(248., 304.);
        let mut focus = FocusState::default();
        assert!(!docks.visible_on(Side::Bottom));
        docks.record_preview_open();
        docks.show(ToolWindowId::RefactorPreview, &mut focus, |_| true);
        docks.set_maximized(true);
        docks.close_preview(&mut focus, |_| true);
        assert!(docks.maximized());
        assert!(docks.showing(ToolWindowId::Terminal));
    }

    #[test]
    fn show_never_toggles_a_window_off() {
        let mut docks = Docks::new(248., 304.);
        let mut focus = FocusState::default();
        docks.show(ToolWindowId::Run, &mut focus, |_| true);
        docks.show(ToolWindowId::Run, &mut focus, |_| true);
        assert!(docks.showing(ToolWindowId::Run));
        assert!(focus.owns(FocusRegion::Dock));
    }

    #[test]
    fn an_unavailable_window_is_skipped_when_showing_saving_and_restoring() {
        let mut docks = Docks::new(248., 304.);
        let mut focus = FocusState::default();
        let available = |id| id != ToolWindowId::Run;
        docks.show(ToolWindowId::Run, &mut focus, available);
        assert!(!docks.visible_on(Side::Bottom));
        docks.show(ToolWindowId::Run, &mut focus, |_| true);
        assert_eq!(
            docks.layout(available).sides[Side::Bottom.index()].active,
            Some(ToolWindowId::Terminal)
        );
        let layout = docks.layout(|_| true);
        docks.restore(layout, available);
        assert!(docks.showing(ToolWindowId::Terminal));
        assert!(!docks.showing(ToolWindowId::Run));
    }

    #[test]
    fn an_id_with_no_default_side_lands_on_the_bottom() {
        let docks = Docks::new(248., 304.);
        assert_eq!(docks.side_of(ToolWindowId::Project), Side::Left);
        assert_eq!(docks.side_of(ToolWindowId::Terminal), Side::Bottom);
    }

    #[test]
    fn moving_a_window_makes_it_active_on_the_new_side() {
        let mut docks = Docks::new(248., 304.);
        let mut focus = FocusState::default();
        docks.move_to(ToolWindowId::Run, Side::Right, &mut focus, |_| true);
        assert_eq!(docks.side_of(ToolWindowId::Run), Side::Right);
        assert!(docks.showing(ToolWindowId::Run));
        assert_eq!(docks.focused_side(&focus), Some(Side::Right));
    }

    #[test]
    fn the_side_it_left_falls_back_to_its_first_window() {
        let mut docks = Docks::new(248., 304.);
        let mut focus = FocusState::default();
        docks.show(ToolWindowId::Run, &mut focus, |_| true);
        docks.move_to(ToolWindowId::Run, Side::Right, &mut focus, |_| true);
        assert!(docks.showing(ToolWindowId::Terminal));
    }

    #[test]
    fn a_side_left_empty_is_hidden() {
        let mut docks = Docks::new(248., 304.);
        let mut focus = FocusState::default();
        docks.move_to(ToolWindowId::Project, Side::Right, &mut focus, |_| true);
        docks.move_to(ToolWindowId::Structure, Side::Right, &mut focus, |_| true);
        assert!(!docks.visible_on(Side::Left));
        assert_eq!(docks.active_on(Side::Left), None);
    }

    #[test]
    fn git_defaults_to_the_bottom_dock_and_round_trips_its_layout_id() {
        use super::super::dock_layout::LayoutWriter;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut docks = Docks::new(248., 304.);
        assert_eq!(docks.side_of(ToolWindowId::Git), Side::Bottom);
        let (writer, _) = LayoutWriter::load(temp.path(), &root, docks.layout(|_| true));
        docks.show(ToolWindowId::Git, &mut FocusState::default(), |_| true);
        let layout = docks.layout(|_| true);
        writer.write(1, &layout).unwrap();

        let mut restored = Docks::new(248., 304.);
        let (_, saved) = LayoutWriter::load(temp.path(), &root, restored.layout(|_| true));
        restored.restore(saved.unwrap(), |_| true);
        assert_eq!(restored.layout(|_| true), layout);
        assert!(restored.showing(ToolWindowId::Git));
    }
    #[test]
    fn the_coverage_window_defaults_to_right() {
        let docks = Docks::new(248., 304.);
        assert_eq!(docks.side_of(ToolWindowId::Coverage), Side::Right);
    }
}
