use super::*;
use gpui::{
    AppContext, Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window,
};

fn init(cx: &mut App) {
    gpui_component::init(cx);
    register_fonts(cx);
}

#[gpui::test]
fn theme_setting_dark_overrides_a_light_system(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init(cx);
        let settings = Settings {
            theme: ThemeSetting::Dark,
            ..Default::default()
        };
        apply_appearance_with_settings(WindowAppearance::Light, None, &settings, cx);
        assert_eq!(
            cx.global::<ThemeAdapter>().theme.appearance,
            Appearance::Dark
        );
        assert_eq!(
            gpui_component::Theme::global(cx).mode,
            gpui_component::ThemeMode::Dark
        );
        appearance_changed(WindowAppearance::Light, cx);
        assert_eq!(
            cx.global::<ThemeAdapter>().theme.appearance,
            Appearance::Dark
        );
        apply_settings(
            &Settings {
                theme: ThemeSetting::Light,
                ..settings
            },
            cx,
        );
        assert_eq!(
            cx.global::<ThemeAdapter>().theme.appearance,
            Appearance::Light
        );
    });
}

#[gpui::test]
fn theme_setting_system_follows_an_appearance_change(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init(cx);
        apply_appearance_with_settings(WindowAppearance::Light, None, &Settings::default(), cx);
        assert_eq!(
            cx.global::<ThemeAdapter>().theme.appearance,
            Appearance::Light
        );
        appearance_changed(WindowAppearance::Dark, cx);
        assert_eq!(
            cx.global::<ThemeAdapter>().theme.appearance,
            Appearance::Dark
        );
        appearance_changed(WindowAppearance::VibrantLight, cx);
        assert_eq!(
            cx.global::<ThemeAdapter>().theme.appearance,
            Appearance::Light
        );
    });
}

#[gpui::test]
fn environment_override_beats_the_setting(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init(cx);
        let settings = Settings {
            theme: ThemeSetting::Dark,
            ..Default::default()
        };
        apply_appearance_with_settings(WindowAppearance::Dark, Some("light"), &settings, cx);
        assert_eq!(
            cx.global::<ThemeAdapter>().theme.appearance,
            Appearance::Light
        );
        appearance_changed(WindowAppearance::Dark, cx);
        apply_settings(&settings, cx);
        assert_eq!(
            cx.global::<ThemeAdapter>().theme.appearance,
            Appearance::Light
        );
    });
}

#[gpui::test]
fn theme_setting_is_in_force_on_the_first_render(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("settings.json"),
        r#"{"theme":"dark"}"#,
    )
    .unwrap();
    let settings = crate::foundation::read_settings(directory.path());
    let first = std::rc::Rc::new(std::cell::Cell::new(None));
    struct Probe {
        view: gpui::Entity<crate::foundation::Foundation>,
        first: std::rc::Rc<std::cell::Cell<Option<Appearance>>>,
    }
    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            if self.first.get().is_none() {
                self.first
                    .set(Some(cx.global::<ThemeAdapter>().theme.appearance));
            }
            gpui::div().size_full().child(self.view.clone())
        }
    }
    cx.update(|cx| {
        init(cx);
        apply_appearance_with_settings(
            WindowAppearance::Light,
            None,
            settings.as_ref().unwrap(),
            cx,
        );
        crate::actions::install_keymap(Ok(Default::default()), |_| {}, cx);
    });
    cx.add_window(|window, cx| {
        let view = cx.new(|cx| {
            crate::foundation::Foundation::with_settings(
                window,
                cx,
                directory.path().into(),
                settings,
            )
        });
        Probe {
            view,
            first: first.clone(),
        }
    });
    cx.run_until_parked();
    assert_eq!(first.get(), Some(Appearance::Dark));
}
