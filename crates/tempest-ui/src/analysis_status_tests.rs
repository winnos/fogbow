use crate::{
    actions,
    foundation::Foundation,
    state::{actions::ActionId, analysis::Level, theme::Appearance, tooltip::Content},
    theme_adapter::{ThemeAdapter, color},
};
use gpui::{Entity, Hsla, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use std::{cell::RefCell, fs, time::Duration};
use tempfile::TempDir;

type MenuInk = Vec<(usize, bool, Hsla)>;

thread_local! {
    static MENU_INK: RefCell<Option<MenuInk>> = const { RefCell::new(None) };
}

pub(crate) fn observe_menu_ink(depth: usize, row: usize, check: bool, ink: Hsla) {
    if depth == 0 {
        MENU_INK.with_borrow_mut(|painted| {
            if let Some(painted) = painted {
                painted.push((row, check, ink));
            }
        });
    }
}

struct Shell {
    project: TempDir,
    view: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Shell {
    fn new(cx: &mut TestAppContext) -> Self {
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            app.bind_keys(actions::key_bindings(app));
        });
        let project = tempfile::tempdir().unwrap();
        for (name, contents) in [
            ("main.ts", "export const main = 1;\n"),
            ("config.json", "{}\n"),
            ("notes.md", "# Notes\n"),
        ] {
            fs::write(project.path().join(name), contents).unwrap();
        }
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_project(project.path().to_owned(), cx);
            view.show_shell(cx);
            window.activate_window();
            view
        });
        let visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        Self {
            project,
            view: window.root(cx).unwrap(),
            visual,
        }
    }

    fn open(&mut self, name: &str) {
        let path = self.project.path().join(name);
        self.view
            .update(&mut self.visual, |view, cx| view.open_document(path, cx));
        self.visual.run_until_parked();
    }

    fn click(&mut self, name: &'static str) {
        let bounds = self.visual.debug_bounds(name).unwrap();
        self.visual
            .simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        self.visual
            .simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        self.visual.run_until_parked();
    }

    fn show_power_save(&mut self) {
        self.visual.dispatch_action(actions::TogglePowerSave);
        self.visual.run_until_parked();
    }

    fn power_save(&self) -> bool {
        self.view
            .read_with(&self.visual, |view, _| view.power_save())
    }

    fn menu_rows(&self) -> Vec<(Option<ActionId>, bool)> {
        self.view.read_with(&self.visual, |view, _| {
            view.menu.as_ref().unwrap().state.levels[0]
                .rows
                .iter()
                .map(|row| (row.action, row.checked))
                .collect()
        })
    }

    fn paint_menu_ink(&mut self) -> MenuInk {
        MENU_INK.replace(Some(Vec::new()));
        self.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        MENU_INK.take().unwrap()
    }
}

#[gpui::test]
fn the_widget_shows_the_level_of_the_active_file_only_for_covered_files(cx: &mut TestAppContext) {
    let mut shell = Shell::new(cx);
    assert!(shell.visual.debug_bounds("highlighting-level").is_none());
    shell.open("main.ts");
    shell.view.read_with(&shell.visual, |view, _| {
        assert_eq!(
            view.tooltips.content_for("highlighting-level"),
            Some(Content::Text("Highlighting: All problems".into()))
        );
    });
    assert!(shell.visual.debug_bounds("highlighting-icon-all").is_some());
    assert!(
        shell
            .visual
            .debug_bounds("highlighting-level-label")
            .is_none()
    );
    shell.visual.dispatch_action(actions::HighlightNone);
    shell.visual.run_until_parked();
    assert!(
        shell
            .visual
            .debug_bounds("highlighting-icon-none")
            .is_some()
    );
    assert!(
        shell
            .visual
            .debug_bounds("highlighting-level-label")
            .is_some()
    );

    shell.open("config.json");
    assert!(shell.visual.debug_bounds("highlighting-icon-all").is_some());
    shell.open("notes.md");
    assert!(shell.visual.debug_bounds("highlighting-level").is_none());
    shell.visual.simulate_keystrokes("alt-shift-cmd-h");
    shell.visual.run_until_parked();
    assert!(shell.visual.debug_bounds("menu-overlay").is_none());
    shell.open("main.ts");
    assert!(
        shell
            .visual
            .debug_bounds("highlighting-icon-none")
            .is_some()
    );
}

#[gpui::test]
fn the_popup_marks_the_current_level_and_sets_another(cx: &mut TestAppContext) {
    let mut shell = Shell::new(cx);
    shell.open("main.ts");
    shell.click("highlighting-level");
    assert_eq!(
        shell.menu_rows(),
        [
            (Some(ActionId::HighlightAllProblems), true),
            (Some(ActionId::HighlightSyntaxOnly), false),
            (Some(ActionId::HighlightNone), false),
            (None, false),
            (Some(ActionId::TogglePowerSave), false),
        ]
    );
    assert!(shell.visual.debug_bounds("menu-check-0-0").is_some());
    assert!(
        shell
            .visual
            .debug_bounds("menu-annotation-icon-0-0")
            .is_none()
    );
    assert!(shell.visual.debug_bounds("menu-check-0-1").is_none());
    assert!(
        shell
            .visual
            .debug_bounds("menu-annotation-icon-0-1")
            .is_none()
    );
    let painted = shell.paint_menu_ink();
    let ink = |row| {
        painted
            .iter()
            .filter_map(|&(index, check, ink)| (index == row).then_some((check, ink)))
            .collect::<Vec<_>>()
    };
    let theme = ThemeAdapter::new(Appearance::Dark).theme.color;
    let primary = color(theme.text_primary);
    assert_eq!(ink(0), [(false, primary), (true, color(theme.accent_fg))]);
    assert_eq!(ink(1), [(false, primary)]);
    shell.click("menu-row-0-1");
    assert_eq!(
        shell
            .view
            .read_with(&shell.visual, |view, _| view.highlighting_level()),
        Some(Level::Syntax)
    );
    assert!(
        shell
            .visual
            .debug_bounds("highlighting-icon-syntax")
            .is_some()
    );
    shell.click("highlighting-level");
    assert!(shell.menu_rows()[1].1);
    shell.click("highlighting-level");
    shell
        .visual
        .executor()
        .advance_clock(Duration::from_millis(300));
    shell.visual.run_until_parked();
    assert!(shell.visual.debug_bounds("menu-overlay").is_none());
}

#[gpui::test]
fn the_shortcut_opens_the_popup_on_the_widget(cx: &mut TestAppContext) {
    let mut shell = Shell::new(cx);
    shell.open("main.ts");
    shell.view.update(&mut shell.visual, |view, cx| {
        view.settings.status_bar_items_background_tasks = false;
        cx.notify();
    });
    shell.visual.run_until_parked();
    shell.visual.simulate_keystrokes("alt-shift-cmd-h");
    shell.visual.run_until_parked();
    let widget = shell.visual.debug_bounds("highlighting-level").unwrap();
    let panel = shell.visual.debug_bounds("menu-panel-0").unwrap();
    assert_eq!(panel.right(), widget.right());
    assert!(panel.bottom() <= widget.top());

    shell.view.update(&mut shell.visual, |view, cx| {
        view.clear_menu(cx);
        view.settings.status_bar_items_background_tasks = true;
        cx.notify();
    });
    shell.visual.run_until_parked();
    shell.visual.simulate_keystrokes("alt-shift-cmd-h");
    shell.visual.run_until_parked();
    let widget = shell.visual.debug_bounds("highlighting-level").unwrap();
    let panel = shell.visual.debug_bounds("menu-panel-0").unwrap();
    assert_eq!(panel.left(), widget.left());
    assert!(panel.bottom() <= widget.top());

    shell.visual.simulate_keystrokes("down down enter");
    shell.visual.run_until_parked();
    assert!(
        shell
            .visual
            .debug_bounds("highlighting-icon-syntax")
            .is_some()
    );
}

#[gpui::test]
fn the_power_save_indicator_appears_only_while_on_and_a_click_turns_it_off(
    cx: &mut TestAppContext,
) {
    let mut shell = Shell::new(cx);
    shell.open("main.ts");
    assert!(shell.visual.debug_bounds("power-save-indicator").is_none());
    shell.show_power_save();
    let widget = shell.visual.debug_bounds("highlighting-level").unwrap();
    let indicator = shell.visual.debug_bounds("power-save-indicator").unwrap();
    assert!(widget.right() < indicator.left());
    shell.click("power-save-indicator");
    assert!(shell.visual.debug_bounds("power-save-indicator").is_none());
    assert!(!shell.power_save());
}

#[gpui::test]
fn the_popup_toggles_power_save(cx: &mut TestAppContext) {
    let mut shell = Shell::new(cx);
    shell.open("main.ts");
    shell.click("highlighting-level");
    shell.click("menu-row-0-4");
    assert!(shell.power_save());
    shell.click("highlighting-level");
    assert_eq!(
        shell.menu_rows()[4],
        (Some(ActionId::TogglePowerSave), true)
    );
    assert!(shell.visual.debug_bounds("menu-check-0-4").is_some());
    assert!(
        shell
            .visual
            .debug_bounds("menu-annotation-icon-0-4")
            .is_none()
    );
    shell.click("menu-row-0-4");
    assert!(!shell.power_save());
}

#[gpui::test]
fn the_widget_is_dimmed_in_power_save(cx: &mut TestAppContext) {
    let mut shell = Shell::new(cx);
    shell.open("main.ts");
    shell.visual.dispatch_action(actions::HighlightSyntaxOnly);
    shell.visual.run_until_parked();
    let theme = ThemeAdapter::new(Appearance::Dark);
    shell.view.read_with(&shell.visual, |view, _| {
        assert_eq!(
            view.highlighting_status_tint(&theme),
            color(theme.theme.color.text_secondary)
        );
        assert_eq!(
            view.tooltips.content_for("highlighting-level"),
            Some(Content::Text("Highlighting: Syntax only".into()))
        );
    });
    assert!(
        shell
            .visual
            .debug_bounds("highlighting-level-label")
            .is_some()
    );
    shell.show_power_save();
    shell.view.read_with(&shell.visual, |view, _| {
        assert_eq!(view.highlighting_status_tint(&theme), color(theme.theme.color.text_disabled));
        assert_eq!(
            view.tooltips.content_for("highlighting-level"),
            Some(Content::Text(
                "Power Save Mode limits this file to syntax errors · the TypeScript server still analyses open files"
                    .into()
            ))
        );
    });
    assert!(
        shell
            .visual
            .debug_bounds("highlighting-icon-syntax")
            .is_some()
    );
    assert!(
        shell
            .visual
            .debug_bounds("highlighting-level-label")
            .is_none()
    );
}

#[gpui::test]
fn the_driver_can_hide_the_widget_and_disable_its_action(cx: &mut TestAppContext) {
    let mut shell = Shell::new(cx);
    shell.open("main.ts");
    shell.view.update(&mut shell.visual, |view, cx| {
        view.hide_highlighting_widget_for_driver();
        cx.notify();
    });
    shell.visual.run_until_parked();
    assert!(shell.visual.debug_bounds("highlighting-level").is_none());
    shell.view.read_with(&shell.visual, |view, _| {
        let context = view.action_context();
        assert!(!ActionId::HighlightingLevel.spec().enabled(&context, true));
        assert!(ActionId::HighlightSyntaxOnly.spec().enabled(&context, true));
    });
    shell.visual.simulate_keystrokes("alt-shift-cmd-h");
    shell.visual.run_until_parked();
    assert!(shell.visual.debug_bounds("menu-overlay").is_none());
}
