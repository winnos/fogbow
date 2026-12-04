use super::*;
use crate::{input::tests::setup, state::settings::Settings};
use gpui::TestAppContext;

#[gpui::test]
fn applying_settings_only_enumerates_fonts_when_the_family_changes(cx: &mut TestAppContext) {
    use crate::theme_adapter::{self, FONT_ENUMERATIONS};

    cx.update(|cx| {
        gpui_component::init(cx);
        theme_adapter::register_fonts(cx);
        cx.set_global(ThemeAdapter::new(Appearance::Dark));

        let mut settings = Settings::default();
        let before = FONT_ENUMERATIONS.get();
        theme_adapter::apply_settings(&settings, cx);
        assert_eq!(FONT_ENUMERATIONS.get(), before + 1);

        settings.font_size += 1;
        theme_adapter::apply_settings(&settings, cx);
        assert_eq!(FONT_ENUMERATIONS.get(), before + 1);

        settings.font_family = "Tempest deliberately nonexistent font family".into();
        theme_adapter::apply_settings(&settings, cx);
        assert_eq!(FONT_ENUMERATIONS.get(), before + 2);
        assert_eq!(
            cx.global::<ThemeAdapter>().code_family().as_ref(),
            Scales::load().unwrap().font.code.family
        );
    });
}

#[gpui::test]
fn font_size_setting_changes_the_painted_line_pitch(cx: &mut TestAppContext) {
    let (_directory, owner, mut v) = setup(cx, b"one\ntwo\nthree");
    let before = owner.read_with(&v, |view, _| {
        view.documents
            .active()
            .unwrap()
            .viewport
            .borrow()
            .content_height
    });
    owner.update(&mut v, |view, cx| {
        view.apply_settings(
            Ok(Settings {
                font_size: 20,
                line_height: 1.8,
                ..Default::default()
            }),
            cx,
        )
    });
    v.run_until_parked();
    let after = owner.read_with(&v, |view, _| {
        view.documents
            .active()
            .unwrap()
            .viewport
            .borrow()
            .content_height
    });
    assert!(after > before);
    v.update(|window, cx| {
        let view = owner.read(cx);
        let bounds = view.input.bounds.unwrap().1;
        let first = view.input_range_bounds(0..0, bounds, window, cx).unwrap();
        let second = view.input_range_bounds(4..4, bounds, window, cx).unwrap();
        assert!((f32::from(second.top() - first.top()) - 36.).abs() < 0.001);
        assert!(
            (after - 3. * 36.).abs() < 0.001,
            "painted viewport extent follows the line pitch"
        );
        assert_eq!(
            cx.global::<ThemeAdapter>().scales.typography.code_md.size,
            20.
        );
    });
}

#[gpui::test]
fn unknown_font_family_falls_back_to_the_token_family(cx: &mut TestAppContext) {
    let (_directory, owner, mut v) = setup(cx, b"font family");
    owner.update(&mut v, |view, cx| {
        view.apply_settings(
            Ok(Settings {
                font_family: "Tempest deliberately nonexistent font family".into(),
                ..Default::default()
            }),
            cx,
        )
    });
    v.run_until_parked();
    v.read(|cx| {
        let token_family = Scales::load().unwrap().font.code.family;
        let adapter = cx.global::<ThemeAdapter>();
        assert_eq!(adapter.code_family().as_ref(), token_family);
        assert_eq!(
            adapter
                .font(true, &adapter.scales.typography.code_md, false)
                .family
                .as_ref(),
            token_family
        );
        assert_eq!(
            adapter.settings.font_family,
            "Tempest deliberately nonexistent font family"
        );
    });
}

#[gpui::test]
fn long_line_segments_are_rebuilt_after_a_font_change(cx: &mut TestAppContext) {
    let text = "m😀".repeat(crate::state::editor::LONG_LINE_BYTES);
    let (_directory, owner, mut v) = setup(cx, text.as_bytes());
    let (before, before_width, before_glyph_widths, version) = owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        let viewport = doc.viewport.borrow();
        assert!(!viewport.glyph_widths.is_empty());
        let index = viewport.segments[&0].clone();
        let width = index.width;
        (index, width, viewport.glyph_widths.clone(), doc.version)
    });
    owner.update(&mut v, |view, cx| {
        view.apply_settings(
            Ok(Settings {
                font_size: 24,
                ..Default::default()
            }),
            cx,
        )
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(
            doc.version, version,
            "font changes do not edit the document"
        );
        let viewport = doc.viewport.borrow();
        let index = &viewport.segments[&0];
        assert!(!std::sync::Arc::ptr_eq(&before, index));
        assert!(index.width > before_width);
        for (glyph, width) in before_glyph_widths {
            assert!(
                viewport.glyph_widths[&glyph] > width,
                "cached glyph advance must follow the font size"
            );
        }
        assert!(
            !viewport.glyph_widths.is_empty(),
            "width probes were rebuilt as well"
        );
    });
}

#[gpui::test]
fn os_appearance_change_keeps_the_font_setting(cx: &mut TestAppContext) {
    let (_directory, owner, mut v) = setup(cx, b"font settings");
    let settings = Settings {
        font_size: 23,
        line_height: 1.9,
        ..Default::default()
    };
    owner.update(&mut v, |view, cx| {
        view.apply_settings(Ok(settings.clone()), cx)
    });
    v.run_until_parked();
    v.update(|_, cx| {
        appearance_changed(WindowAppearance::Light, cx);
        let adapter = cx.global::<ThemeAdapter>();
        assert_eq!(adapter.settings, settings);
        assert_eq!(adapter.theme.appearance, Appearance::Light);
        assert_eq!(
            adapter.scales.typography.code_md.size,
            settings.font_size as f32
        );
        assert_eq!(
            adapter.scales.typography.code_md.line,
            (settings.font_size as f64 * settings.line_height).round() as f32
        );
        assert_eq!(adapter.code_family().as_ref(), settings.font_family);
    });
}
