//! Quick Switch choices and their ordering within each level.
use super::{
    actions::{ActionContext, ActionId},
    popup,
    settings::{Settings, Theme},
    view_mode::ViewMode,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Level {
    Root,
    Theme,
    ViewMode,
    Keymap,
    Look,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Choice {
    Open(Level),
    Theme(Theme),
    View(ActionId, Option<ViewMode>),
    DefaultKeymap,
    EditKeymap,
    Look(Look),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Look {
    NavigationBar,
    Breadcrumbs,
    CodeVision,
    StickyLines,
    IndentGuides,
}

impl Level {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Root => "Quick Switch",
            Self::Theme => "Quick Switch › Theme",
            Self::ViewMode => "Quick Switch › View Mode",
            Self::Keymap => "Quick Switch › Keymap",
            Self::Look => "Quick Switch › Look",
        }
    }

    pub(crate) fn parent(self) -> Option<Self> {
        (self != Self::Root).then_some(Self::Root)
    }

    pub(crate) fn choices(self) -> &'static [Choice] {
        match self {
            Self::Root => &[
                Choice::Open(Self::Theme),
                Choice::Open(Self::ViewMode),
                Choice::Open(Self::Keymap),
                Choice::Open(Self::Look),
            ],
            Self::Theme => &[
                Choice::Theme(Theme::System),
                Choice::Theme(Theme::Light),
                Choice::Theme(Theme::Dark),
            ],
            Self::ViewMode => &[
                Choice::View(ActionId::ToggleFullScreen, None),
                Choice::View(
                    ActionId::ToggleDistractionFree,
                    Some(ViewMode::DistractionFree),
                ),
                Choice::View(ActionId::ToggleZen, Some(ViewMode::Zen)),
                Choice::View(ActionId::TogglePresentation, Some(ViewMode::Presentation)),
            ],
            Self::Keymap => &[Choice::DefaultKeymap, Choice::EditKeymap],
            Self::Look => &[
                Choice::Look(Look::NavigationBar),
                Choice::Look(Look::Breadcrumbs),
                Choice::Look(Look::CodeVision),
                Choice::Look(Look::StickyLines),
                Choice::Look(Look::IndentGuides),
            ],
        }
    }

    pub(crate) fn popup(self, context: &ActionContext, max: usize) -> popup::Popup {
        popup::Popup::new(
            self.choices()
                .iter()
                .map(|choice| popup::Item {
                    text: choice.label().into(),
                    enabled: match choice {
                        Choice::View(action, _) => action.spec().enabled(context, true),
                        _ => true,
                    },
                })
                .collect(),
            max,
        )
    }
}

impl Choice {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Open(Level::Root) => Level::Root.title(),
            Self::Open(Level::Theme) => "Theme…",
            Self::Open(Level::ViewMode) => "View Mode…",
            Self::Open(Level::Keymap) => "Keymap…",
            Self::Open(Level::Look) => "Look…",
            Self::Theme(Theme::System) => "System",
            Self::Theme(Theme::Light) => "Squall Light",
            Self::Theme(Theme::Dark) => "Squall Dark",
            Self::View(action, _) => action.spec().title,
            Self::DefaultKeymap => "Default (macOS)",
            Self::EditKeymap => "Edit keymap.json…",
            Self::Look(look) => look.label(),
        }
    }

    pub(crate) fn checked(self, settings: &Settings, mode: ViewMode, fullscreen: bool) -> bool {
        match self {
            Self::Theme(theme) => settings.theme == theme,
            Self::View(_, view) => view.map_or(fullscreen, |view| view == mode),
            Self::DefaultKeymap => true,
            Self::Look(look) => look.enabled(settings),
            _ => false,
        }
    }
}

impl Look {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::NavigationBar => "Navigation Bar",
            Self::Breadcrumbs => "Breadcrumbs",
            Self::CodeVision => "Code Vision",
            Self::StickyLines => "Sticky Lines",
            Self::IndentGuides => "Indent Guides",
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::NavigationBar => "navigationBar.enabled",
            Self::Breadcrumbs => "editor.breadcrumbs.enabled",
            Self::CodeVision => "editor.codeVision.enabled",
            Self::StickyLines => "editor.stickyLines.enabled",
            Self::IndentGuides => "editor.indentGuides",
        }
    }

    pub(crate) fn enabled(self, settings: &Settings) -> bool {
        match self {
            Self::NavigationBar => settings.navigation_bar_enabled,
            Self::Breadcrumbs => settings.breadcrumbs_enabled,
            Self::CodeVision => settings.code_vision_enabled,
            Self::StickyLines => settings.sticky_lines,
            Self::IndentGuides => settings.indent_guides,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_switch_filter_keeps_original_row_numbers() {
        let mut popup = Level::Theme.popup(&ActionContext::default(), 5);
        popup.filter("dark");
        assert_eq!(popup.filtered.len(), 1);
        assert_eq!(popup.filtered[0].index + 1, 3);
        assert_eq!(popup.key("enter"), popup::Effect::Accept(2));
        assert_eq!(Level::Theme.choices()[2], Choice::Theme(Theme::Dark));
    }

    #[test]
    fn quick_switch_levels_return_to_their_parent() {
        assert_eq!(Level::Root.parent(), None);
        for choice in Level::Root.choices() {
            let Choice::Open(level) = choice else {
                panic!("expected a level, found {choice:?}");
            };
            assert_eq!(level.parent(), Some(Level::Root));
            assert!(!level.choices().is_empty());
        }
        assert_eq!(Level::Root.choices().len(), 4);
    }

    #[test]
    fn quick_switch_checks_the_current_options() {
        let settings = Settings {
            theme: Theme::Light,
            navigation_bar_enabled: true,
            indent_guides: false,
            ..Settings::default()
        };
        let checked = |level: Level| {
            level
                .choices()
                .iter()
                .copied()
                .filter(|choice| choice.checked(&settings, ViewMode::Zen, true))
                .collect::<Vec<_>>()
        };
        assert_eq!(checked(Level::Theme), [Choice::Theme(Theme::Light)]);
        assert_eq!(
            checked(Level::ViewMode),
            [
                Choice::View(ActionId::ToggleFullScreen, None),
                Choice::View(ActionId::ToggleZen, Some(ViewMode::Zen)),
            ]
        );
        assert_eq!(checked(Level::Keymap), [Choice::DefaultKeymap]);
        assert_eq!(
            checked(Level::Look),
            [
                Choice::Look(Look::NavigationBar),
                Choice::Look(Look::Breadcrumbs),
                Choice::Look(Look::CodeVision),
                Choice::Look(Look::StickyLines),
            ]
        );
    }
}
