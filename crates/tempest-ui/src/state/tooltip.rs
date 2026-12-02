//! Tooltip timing and placement, independent of the window toolkit.
use super::actions::ActionId;

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Action(ActionId),
    ToolbarAction(ActionId),
    Text(String),
}
impl Content {
    pub fn lines(&self) -> Vec<String> {
        match self {
            Self::Action(id) => id.spec().tooltip_lines(),
            Self::ToolbarAction(id) => {
                let mut lines = id.spec().tooltip_lines();
                lines[0] = match id {
                    ActionId::Run => "Run".into(),
                    ActionId::Debug => "Debug".into(),
                    ActionId::Settings => "Settings (⌘,)".into(),
                    _ => lines[0].clone(),
                };
                lines
            }
            Self::Text(text) => vec![text.clone()],
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
impl Rect {
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub id: String,
    pub content: Content,
    pub bounds: Rect,
}

#[derive(Default)]
pub struct TooltipState {
    target: Option<Target>,
    since: u64,
    visible: bool,
    suppressed: bool,
}
impl TooltipState {
    /// Returns whether a new delayed reveal needs scheduling. A pointer move is
    /// resolved to one target before this call, so adjacent controls swap atomically.
    pub fn hover(&mut self, target: Option<Target>, now_ms: u64) -> bool {
        if self.target.as_ref().map(|t| &t.id) == target.as_ref().map(|t| &t.id) {
            self.target = target;
            return false;
        }
        let was_visible = self.visible;
        self.target = target;
        self.since = now_ms;
        self.suppressed = false;
        self.visible = was_visible && self.target.is_some();
        self.target.is_some() && !self.visible
    }
    pub fn tick(&mut self, now_ms: u64, delay_ms: u64) {
        if self.target.is_some()
            && !self.suppressed
            && now_ms.saturating_sub(self.since) >= delay_ms
        {
            self.visible = true;
        }
    }
    pub fn hide_on_input(&mut self) {
        self.visible = false;
        self.suppressed = true;
    }
    pub fn visible(&self) -> Option<&Target> {
        self.target.as_ref().filter(|_| self.visible)
    }
}

pub fn place(target: Rect, panel: [f32; 2], viewport: [f32; 2], gap: f32, margin: f32) -> [f32; 2] {
    let inset_x = margin.min(((viewport[0] - panel[0]) / 2.).max(0.));
    let inset_y = margin.min(((viewport[1] - panel[1]) / 2.).max(0.));
    let x = target
        .x
        .max(inset_x)
        .min((viewport[0] - panel[0] - inset_x).max(inset_x));
    let below = target.y + target.height + gap;
    let y = if below + panel[1] <= viewport[1] - inset_y {
        below
    } else {
        target.y - gap - panel[1]
    };
    [
        x,
        y.max(inset_y)
            .min((viewport[1] - panel[1] - inset_y).max(inset_y)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target(id: &str) -> Target {
        Target {
            id: id.into(),
            content: Content::Action(ActionId::Back),
            bounds: Rect::default(),
        }
    }
    #[test]
    fn tooltip_shows_after_the_delay_and_not_on_press() {
        let mut s = TooltipState::default();
        assert!(s.hover(Some(target("back")), 100));
        s.tick(699, 600);
        assert!(s.visible().is_none());
        s.tick(700, 600);
        assert!(s.visible().is_some());
        s.hide_on_input();
        s.tick(2000, 600);
        assert!(s.visible().is_none());
        assert!(!s.hover(Some(target("back")), 2001));
        s.tick(3000, 600);
        assert!(s.visible().is_none());
    }
    #[test]
    fn tooltip_swaps_at_once_when_one_is_already_showing() {
        let mut s = TooltipState::default();
        s.hover(Some(target("back")), 0);
        s.tick(600, 600);
        assert!(!s.hover(Some(target("forward")), 601));
        assert_eq!(s.visible().unwrap().id, "forward");
    }
    #[test]
    fn tooltip_hides_on_leave_press_and_key() {
        for input in [false, true] {
            let mut s = TooltipState::default();
            s.hover(Some(target("back")), 0);
            s.tick(600, 600);
            if input {
                s.hide_on_input();
            } else {
                s.hover(None, 601);
            }
            assert!(s.visible().is_none());
            s.hover(None, 700);
            assert!(s.hover(Some(target("back")), 701));
            s.tick(1301, 600);
            assert!(s.visible().is_some());
        }
    }
    #[test]
    fn target_relayout_keeps_the_delay_and_updates_its_bounds() {
        let mut state = TooltipState::default();
        state.hover(Some(target("back")), 0);
        let mut moved = target("back");
        moved.bounds.x = 120.;
        assert!(!state.hover(Some(moved), 500));
        state.tick(600, 600);
        assert_eq!(state.visible().unwrap().bounds.x, 120.);
    }
    #[test]
    fn tooltip_stays_inside_the_window() {
        let right_bottom = Rect {
            x: 970.,
            y: 760.,
            width: 26.,
            height: 24.,
        };
        assert_eq!(
            place(right_bottom, [180., 26.], [1000., 800.], 6., 8.),
            [812., 728.]
        );
        assert_eq!(
            place(
                Rect {
                    x: 70.,
                    y: 8.,
                    width: 26.,
                    height: 24.
                },
                [180., 26.],
                [1000., 800.],
                6.,
                8.
            ),
            [70., 38.]
        );
        assert_eq!(
            place(Rect::default(), [280., 50.], [150., 40.], 6., 8.),
            [0., 0.]
        );
    }
    #[test]
    fn future_action_tooltip_has_two_lines_and_a_live_one_has_one() {
        assert_eq!(ActionId::Back.spec().tooltip_lines(), ["Back (⌘[)"]);
        assert_eq!(ActionId::Debug.spec().tooltip_lines(), ["Debug (⌘5)"]);
        assert_eq!(ActionId::Git.spec().tooltip_lines(), ["Git (⌘9)"]);
        let future = super::super::actions::ActionSpec {
            enabled_rule: None,
            ..*ActionId::Git.spec()
        };
        assert_eq!(
            future.tooltip_lines(),
            ["Git (⌘9)", "Coming in milestone 4"]
        );
    }
}
