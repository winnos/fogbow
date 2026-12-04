#![allow(clippy::disallowed_methods)]
//! The single conversion boundary from Squall data to toolkit presentation.
use crate::{
    assets::FONTS,
    state::settings::{Settings, Theme as ThemeSetting},
    state::terminal::{Paint, Reply},
    state::theme::{Appearance, Color, Colors, Scales, Shadow, Theme, TypeStyle},
};
use alacritty_terminal::{
    event::WindowSize,
    vte::ansi::{NamedColor, Rgb},
};
use gpui::{
    App, BoxShadow, Font, FontWeight, Global, Hsla, Pixels, SharedString, Size, WindowAppearance,
    font, point, px, rgba, size,
};
use std::{borrow::Cow, cell::OnceCell};

#[cfg(test)]
thread_local! {
    pub(crate) static FONT_ENUMERATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub struct ThemeAdapter {
    pub theme: Theme,
    pub scales: Scales,
    settings: Settings,
    system: Appearance,
    appearance_override: Option<String>,
    fallback_code_family: String,
    code_family_resolved: bool,
    zoom_size: Option<u32>,
    presentation: OnceCell<Box<Self>>,
}
impl Global for ThemeAdapter {}
impl ThemeAdapter {
    /// Token-only presentation for static specimens; runtime preferences use `with_settings`.
    pub fn new(appearance: Appearance) -> Self {
        let mut adapter = Self::with_settings(appearance, &Settings::default());
        adapter.scales = Scales::load().expect("embedded Squall scales");
        adapter
    }
    pub fn with_settings(appearance: Appearance, settings: &Settings) -> Self {
        let mut scales = Scales::load().expect("embedded Squall scales");
        let fallback_code_family = scales.font.code.family.clone();
        scales.font.code.family = settings.font_family.clone();
        scales.typography.code_md.size = settings.font_size as f32;
        scales.typography.code_md.line =
            (settings.font_size as f64 * settings.line_height).round() as f32;
        Self {
            theme: Theme::load(appearance).expect("embedded Squall theme"),
            scales,
            settings: settings.clone(),
            system: appearance,
            appearance_override: None,
            fallback_code_family,
            code_family_resolved: false,
            zoom_size: None,
            presentation: OnceCell::new(),
        }
    }
    pub fn ui_family(&self) -> SharedString {
        self.scales.font.ui.gpui.clone().into()
    }
    pub fn code_family(&self) -> SharedString {
        self.scales.font.code.family.clone().into()
    }
    fn apply_zoom(&mut self) {
        let size = self.zoom_size.unwrap_or(self.settings.font_size) as f32;
        self.scales.typography.code_md.size = size;
        self.scales.typography.code_md.line =
            (size as f64 * self.settings.line_height).round() as f32;
    }

    pub(crate) fn for_view_mode(&self, mode: crate::state::view_mode::ViewMode) -> &Self {
        if mode != crate::state::view_mode::ViewMode::Presentation {
            return self;
        }
        // Share the existing editor zoom metrics while retaining the user's
        // ordinary session zoom for other windows and for leaving Presentation.
        self.presentation.get_or_init(|| {
            let mut adapter = Self::with_settings(self.theme.appearance, &self.settings);
            adapter.scales.font.code.family = self.scales.font.code.family.clone();
            adapter.zoom_size = Some(self.scales.metric.presentation_font_size as u32);
            adapter.apply_zoom();
            Box::new(adapter)
        })
    }
    pub fn font(&self, code: bool, style: &TypeStyle, italic: bool) -> Font {
        let mut result = font(if code {
            self.code_family()
        } else {
            self.ui_family()
        });
        result.weight = weight(style);
        if italic {
            result = result.italic();
        }
        result
    }
}

pub fn length(value: f32) -> Pixels {
    px(value)
}
/// Suppress a toolkit-owned fill when the widget spec calls for no track.
pub fn no_fill() -> Hsla {
    gpui::transparent_black()
}
pub fn rotation(turns: f32) -> gpui::Transformation {
    gpui::Transformation::rotate(gpui::radians(turns * std::f32::consts::TAU))
}
pub fn color(value: Color) -> Hsla {
    rgba(u32::from_be_bytes(value.0)).into()
}

#[derive(Clone, Copy)]
pub(crate) struct TerminalPalette {
    ansi: [Color; 16],
    pub foreground: Color,
    pub background: Color,
    pub cursor: Color,
    dim_opacity: f32,
}

impl TerminalPalette {
    pub(crate) fn new(colors: &Colors) -> Self {
        let background = color(colors.surface_editor).l;
        let regular = (color(colors.text_primary).l - background).abs();
        let dimmed = (color(colors.text_disabled).l - background).abs();
        Self {
            ansi: [
                colors.terminal_ansi_black,
                colors.terminal_ansi_red,
                colors.terminal_ansi_green,
                colors.terminal_ansi_yellow,
                colors.terminal_ansi_blue,
                colors.terminal_ansi_magenta,
                colors.terminal_ansi_cyan,
                colors.terminal_ansi_white,
                colors.terminal_ansi_bright_black,
                colors.terminal_ansi_bright_red,
                colors.terminal_ansi_bright_green,
                colors.terminal_ansi_bright_yellow,
                colors.terminal_ansi_bright_blue,
                colors.terminal_ansi_bright_magenta,
                colors.terminal_ansi_bright_cyan,
                colors.terminal_ansi_bright_white,
            ],
            foreground: colors.text_primary,
            background: colors.surface_editor,
            cursor: colors.editor_caret,
            // Derive faint intensity from Squall's disabled text level.
            dim_opacity: if regular > 0. {
                (dimmed / regular).min(1.)
            } else {
                1.
            },
        }
    }

    fn indexed(&self, index: u8) -> Color {
        match index {
            0..=15 => self.ansi[usize::from(index)],
            16..=231 => {
                let cube = index - 16;
                let channel = |level| if level == 0 { 0 } else { 55 + 40 * level };
                Color([
                    channel(cube / 36),
                    channel(cube / 6 % 6),
                    channel(cube % 6),
                    255,
                ])
            }
            232..=255 => {
                let gray = 8 + 10 * (index - 232);
                Color([gray, gray, gray, 255])
            }
        }
    }

    fn query_color(&self, index: usize) -> Option<Rgb> {
        let Color([r, g, b, _]) = match index {
            index if index == NamedColor::Foreground as usize => self.foreground,
            index if index == NamedColor::Background as usize => self.background,
            index if index == NamedColor::Cursor as usize => self.cursor,
            index => self.indexed(u8::try_from(index).ok()?),
        };
        Some(Rgb { r, g, b })
    }
}

pub(crate) fn terminal_paint(
    paint: Paint,
    default: Color,
    dim: bool,
    palette: &TerminalPalette,
) -> Hsla {
    let value = match paint {
        Paint::Default => default,
        Paint::Ansi(index) => palette
            .ansi
            .get(usize::from(index))
            .copied()
            .unwrap_or(default),
        Paint::Indexed(index) => palette.indexed(index),
        Paint::Rgb(r, g, b) => Color([r, g, b, 255]),
    };
    let color = color(value);
    if dim {
        color.opacity(palette.dim_opacity)
    } else {
        color
    }
}

/// Resolve an emulator response using the session's display information.
pub fn resolve_terminal_reply(
    reply: Reply,
    colors: &Colors,
    metrics: WindowSize,
) -> Option<String> {
    resolve_terminal_display_reply(reply, &TerminalPalette::new(colors), metrics)
}

pub(crate) fn resolve_terminal_display_reply(
    reply: Reply,
    palette: &TerminalPalette,
    metrics: WindowSize,
) -> Option<String> {
    match reply {
        Reply::Write(text) => Some(text),
        Reply::Color(index, format) => palette.query_color(index).map(|rgb| format(rgb)),
        Reply::Size(format) => Some(format(metrics)),
    }
}

pub fn weight(style: &TypeStyle) -> FontWeight {
    FontWeight(f32::from(style.weight))
}
pub fn shadow(value: Shadow) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: color(value.color),
        offset: point(length(value.offset[0]), length(value.offset[1])),
        blur_radius: length(value.blur),
        spread_radius: length(0.),
        inset: false,
    }]
}
// Scene geometry is a harness contract, not a user-interface design token.
pub fn capture_size() -> Size<Pixels> {
    size(length(1440.), length(900.))
}

pub fn selected_appearance(
    system: Appearance,
    override_value: Option<&str>,
) -> Result<Appearance, String> {
    match override_value {
        None => Ok(system),
        Some("dark") => Ok(Appearance::Dark),
        Some("light") => Ok(Appearance::Light),
        Some(value) => Err(format!(
            "invalid TEMPEST_APPEARANCE {value:?}; expected dark or light"
        )),
    }
}
pub fn system_appearance(value: WindowAppearance) -> Appearance {
    match value {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => Appearance::Dark,
        _ => Appearance::Light,
    }
}
pub fn register_fonts(cx: &App) {
    cx.text_system()
        .add_fonts(FONTS.iter().map(|font| Cow::Borrowed(font.bytes)).collect())
        .expect("embedded complete Plex fonts");
}

macro_rules! component_mapping {
    ($($field:ident => $($token:ident).+),+ $(,)?) => {
        pub const COMPONENT_TOKEN_MAPPING: &[(&str, &str)] = &[$((stringify!($field), stringify!($($token).+))),+];
        fn component_colors(theme: &Theme) -> gpui_component::theme::ThemeColor {
            let mut colors = gpui_component::theme::ThemeColor::default();
            $(colors.$field = color(theme.$($token).+);)+
            colors
        }
    };
}
component_mapping!(
    accent => color.fill_hover,
    accent_foreground => color.text_primary,
    accordion => color.surface_chrome,
    background => color.surface_editor,
    border => color.border_default,
    button => color.surface_chrome,
    button_active => color.fill_active,
    button_foreground => color.text_primary,
    button_hover => color.fill_hover,
    button_danger => color.diag_error,
    button_danger_active => color.diag_error,
    button_danger_foreground => color.text_primary,
    button_danger_hover => color.diag_error,
    button_info => color.diag_info,
    button_info_active => color.diag_info,
    button_info_foreground => color.text_primary,
    button_info_hover => color.diag_info,
    button_primary => color.accent_base,
    button_primary_active => color.accent_pressed,
    button_primary_foreground => color.text_on_accent,
    button_primary_hover => color.accent_hover,
    button_secondary => color.fill_active,
    button_secondary_active => color.fill_active,
    button_secondary_foreground => color.text_primary,
    button_secondary_hover => color.fill_hover,
    button_success => color.status_ready,
    button_success_active => color.status_ready,
    button_success_foreground => color.text_primary,
    button_success_hover => color.status_ready,
    button_warning => color.diag_warning,
    button_warning_active => color.diag_warning,
    button_warning_foreground => color.text_primary,
    button_warning_hover => color.diag_warning,
    group_box => color.surface_raised,
    group_box_foreground => color.text_primary,
    caret => color.editor_caret,
    chart_1 => color.diag_info,
    chart_2 => color.file_tsx,
    chart_3 => color.diag_info,
    chart_4 => color.file_json,
    chart_5 => color.diag_warning,
    chart_bullish => color.status_ready,
    chart_bearish => color.diag_warning,
    chart_grid => color.border_subtle,
    danger => color.diag_error,
    danger_active => color.diag_error,
    danger_foreground => color.text_primary,
    danger_hover => color.diag_error,
    description_list_label => color.surface_chrome,
    description_list_label_foreground => color.text_muted,
    drag_border => color.border_strong,
    drop_target => color.fill_selected,
    foreground => color.text_primary,
    info => color.diag_info,
    info_active => color.diag_info,
    info_foreground => color.text_primary,
    info_hover => color.diag_info,
    input => color.surface_editor,
    link => color.text_primary,
    link_active => color.text_primary,
    link_hover => color.text_primary,
    list => color.surface_editor,
    list_active => color.fill_active,
    list_active_border => color.border_strong,
    list_even => color.surface_chrome,
    list_head => color.surface_chrome,
    list_hover => color.fill_selected,
    list_highlight_foreground => color.text_primary,
    muted => color.fill_active,
    muted_foreground => color.text_muted,
    popover => color.surface_overlay,
    popover_foreground => color.text_primary,
    primary => color.accent_base,
    primary_active => color.accent_pressed,
    primary_foreground => color.text_on_accent,
    primary_hover => color.accent_hover,
    progress_bar => color.accent_base,
    ring => color.focus_ring,
    scrollbar => color.surface_chrome,
    scrollbar_thumb => color.scrollbar_thumb,
    scrollbar_thumb_hover => color.scrollbar_thumb_hover,
    secondary => color.fill_active,
    secondary_active => color.fill_active,
    secondary_foreground => color.text_primary,
    secondary_hover => color.fill_hover,
    selection => color.fill_selected,
    sidebar => color.surface_chrome,
    sidebar_accent => color.fill_selected,
    sidebar_accent_foreground => color.text_primary,
    sidebar_border => color.border_default,
    sidebar_foreground => color.text_primary,
    sidebar_primary => color.surface_chrome,
    sidebar_primary_foreground => color.text_primary,
    skeleton => color.fill_active,
    slider_bar => color.accent_base,
    slider_thumb => color.surface_chrome,
    success => color.status_ready,
    success_foreground => color.text_primary,
    success_hover => color.status_ready,
    success_active => color.status_ready,
    switch => color.fill_active,
    switch_thumb => color.surface_chrome,
    tab => color.fill_active,
    tab_active => color.surface_raised,
    tab_active_foreground => color.text_primary,
    tab_bar => color.surface_chrome,
    tab_bar_segmented => color.fill_active,
    tab_foreground => color.text_muted,
    table => color.surface_editor,
    table_active => color.fill_active,
    table_active_border => color.border_strong,
    table_even => color.surface_chrome,
    table_head => color.surface_chrome,
    table_head_foreground => color.text_primary,
    table_foot => color.surface_chrome,
    table_foot_foreground => color.text_primary,
    table_hover => color.fill_selected,
    table_row_border => color.border_default,
    title_bar => color.surface_chrome,
    title_bar_border => color.border_default,
    status_bar => color.surface_chrome,
    status_bar_border => color.border_default,
    warning => color.diag_warning,
    warning_active => color.diag_warning,
    warning_hover => color.diag_warning,
    warning_foreground => color.text_primary,
    overlay => color.surface_scrim,
    window_border => color.border_default,
    red => color.diag_error,
    red_light => color.diag_error,
    green => color.status_ready,
    green_light => color.status_ready,
    blue => color.diag_info,
    blue_light => color.diag_info,
    yellow => color.diag_warning,
    yellow_light => color.diag_warning,
    magenta => color.file_json,
    magenta_light => color.file_json,
    cyan => color.file_tsx,
    cyan_light => color.file_tsx,
);

pub fn apply_to_gpui_component(adapter: &ThemeAdapter, cx: &mut App) {
    let mode = match adapter.theme.appearance {
        Appearance::Dark => gpui_component::ThemeMode::Dark,
        Appearance::Light => gpui_component::ThemeMode::Light,
    };
    gpui_component::Theme::change(mode, None, cx);
    gpui_component::Theme::update(cx, |theme| {
        theme.colors = component_colors(&adapter.theme);
        theme.font_family = adapter.ui_family();
        theme.font_size = length(adapter.scales.typography.ui_md.size);
        theme.mono_font_family = adapter.code_family();
        theme.mono_font_size = length(adapter.scales.typography.code_md.size);
        theme.radius = length(adapter.scales.radius.md);
        theme.radius_lg = length(adapter.scales.radius.lg);
        theme.window_radius = length(adapter.scales.radius.none);
        theme.shadow = true;
    });
}

fn configured_appearance(system: Appearance, settings: &Settings) -> Appearance {
    match settings.theme {
        ThemeSetting::System => system,
        ThemeSetting::Light => Appearance::Light,
        ThemeSetting::Dark => Appearance::Dark,
    }
}

fn apply(system: Appearance, override_value: Option<&str>, settings: &Settings, cx: &mut App) {
    let appearance = selected_appearance(configured_appearance(system, settings), override_value)
        .expect("validated appearance override");
    let mut adapter = ThemeAdapter::with_settings(appearance, settings);
    let previous = cx.try_global::<ThemeAdapter>();
    adapter.zoom_size = previous.and_then(|previous| previous.zoom_size);
    adapter.apply_zoom();
    adapter.system = system;
    adapter.appearance_override = override_value.map(str::to_owned);
    adapter.scales.font.code.family = previous
        .filter(|previous| {
            previous.code_family_resolved && previous.settings.font_family == settings.font_family
        })
        .map(|previous| previous.scales.font.code.family.clone())
        .unwrap_or_else(|| {
            #[cfg(test)]
            FONT_ENUMERATIONS.set(FONT_ENUMERATIONS.get() + 1);
            cx.text_system()
                .all_font_names()
                .into_iter()
                .find(|name| name.eq_ignore_ascii_case(&settings.font_family))
                .unwrap_or_else(|| adapter.fallback_code_family.clone())
        });
    adapter.code_family_resolved = true;
    apply_to_gpui_component(&adapter, cx);
    cx.set_global(adapter);
    cx.refresh_windows();
}

pub fn apply_appearance_with_settings(
    system: WindowAppearance,
    override_value: Option<&str>,
    settings: &Settings,
    cx: &mut App,
) {
    apply(system_appearance(system), override_value, settings, cx);
}

pub fn apply_appearance(system: WindowAppearance, override_value: Option<&str>, cx: &mut App) {
    let settings = cx
        .try_global::<ThemeAdapter>()
        .map(|adapter| adapter.settings.clone())
        .unwrap_or_default();
    apply_appearance_with_settings(system, override_value, &settings, cx);
}

pub fn appearance_changed(system: WindowAppearance, cx: &mut App) {
    let adapter = cx.global::<ThemeAdapter>();
    let settings = adapter.settings.clone();
    let override_value = adapter.appearance_override.clone();
    apply_appearance_with_settings(system, override_value.as_deref(), &settings, cx);
}

pub fn apply_settings(settings: &Settings, cx: &mut App) {
    let adapter = cx.global::<ThemeAdapter>();
    let system = adapter.system;
    let override_value = adapter.appearance_override.clone();
    apply(system, override_value.as_deref(), settings, cx);
}

/// Session-only editor size override. Actual Size clears it to the latest setting.
pub fn zoom_editor(delta: Option<i32>, cx: &mut App) {
    let range = crate::state::settings::SETTINGS
        .iter()
        .find(|spec| spec.key == "editor.fontSize")
        .and_then(|spec| spec.range)
        .expect("registered editor font size range");
    let adapter = cx.global_mut::<ThemeAdapter>();
    let current = adapter.zoom_size.unwrap_or(adapter.settings.font_size);
    adapter.zoom_size = delta.map(|delta| {
        current
            .saturating_add_signed(delta)
            .clamp(range.0 as u32, range.1 as u32)
    });
    adapter.apply_zoom();
    cx.refresh_windows();
}

#[cfg(test)]
#[path = "appearance_tests.rs"]
mod appearance_tests;

#[cfg(test)]
#[path = "font_tests.rs"]
mod font_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    #[test]
    fn runtime_settings_round_line_height_to_whole_pixels() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let adapter = ThemeAdapter::with_settings(appearance, &Settings::default());
            assert_eq!(adapter.settings.line_height, 1.54);
            assert_eq!(adapter.scales.typography.code_md.line, 20.);
            let settings = Settings {
                font_size: 13,
                line_height: 1.5,
                ..Default::default()
            };
            assert_eq!(
                ThemeAdapter::with_settings(appearance, &settings)
                    .scales
                    .typography
                    .code_md
                    .line,
                20.
            );
        }
    }

    #[gpui::test]
    fn runtime_appearance_reload_and_zoom_keep_whole_pixel_line_heights(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            register_fonts(cx);
            apply_appearance_with_settings(WindowAppearance::Dark, None, &Settings::default(), cx);
            assert_eq!(
                cx.global::<ThemeAdapter>().scales.typography.code_md.line,
                20.
            );
            zoom_editor(Some(1), cx);
            assert_eq!(
                cx.global::<ThemeAdapter>().scales.typography.code_md.line,
                22.
            );
            appearance_changed(WindowAppearance::Light, cx);
            assert_eq!(
                cx.global::<ThemeAdapter>().scales.typography.code_md.line,
                22.
            );
            zoom_editor(None, cx);
            assert_eq!(
                cx.global::<ThemeAdapter>().scales.typography.code_md.line,
                20.
            );
            apply_settings(
                &Settings {
                    font_size: 23,
                    line_height: 1.9,
                    ..Default::default()
                },
                cx,
            );
            assert_eq!(
                cx.global::<ThemeAdapter>().scales.typography.code_md.line,
                44.
            );
        });
    }

    #[test]
    fn every_gpui_component_theme_field_has_a_token_mapping() {
        let recorded: Vec<String> = serde_json::from_str(include_str!(
            "../../../docs/gpui-component-color-fields.json"
        ))
        .unwrap();
        let expected = recorded.iter().map(String::as_str).collect::<BTreeSet<_>>();
        assert_eq!(
            COMPONENT_TOKEN_MAPPING
                .iter()
                .map(|(field, _)| *field)
                .collect::<BTreeSet<_>>(),
            expected
        );
        assert_eq!(COMPONENT_TOKEN_MAPPING.len(), expected.len());
        for appearance in [Appearance::Dark, Appearance::Light] {
            let adapter = ThemeAdapter::new(appearance);
            let actual = serde_json::to_value(component_colors(&adapter.theme)).unwrap();
            assert_eq!(
                actual
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(String::as_str)
                    .collect::<BTreeSet<_>>(),
                expected
            );
            assert!(
                COMPONENT_TOKEN_MAPPING
                    .iter()
                    .all(|(_, token)| !token.is_empty())
            );
        }
    }
    #[test]
    fn appearance_override_selects_the_named_theme() {
        assert_eq!(
            selected_appearance(Appearance::Light, Some("dark")).unwrap(),
            Appearance::Dark
        );
        assert_eq!(
            selected_appearance(Appearance::Dark, Some("light")).unwrap(),
            Appearance::Light
        );
        for system in [Appearance::Dark, Appearance::Light] {
            assert_eq!(selected_appearance(system, None).unwrap(), system);
        }
        assert!(selected_appearance(Appearance::Light, Some("invalid")).is_err());
    }
}

/// Fade progress from the token-timed popup animation.
pub fn fade<T: gpui::Styled>(mut element: T, progress: f32) -> T {
    element.style().opacity = Some(progress);
    element
}

/// Convert the design data's CSS cubic curve to normalized animation progress.
pub fn easing(value: &str) -> Box<dyn Fn(f32) -> f32> {
    let points: Vec<f32> = value
        .strip_prefix("cubic-bezier(")
        .and_then(|v| v.strip_suffix(')'))
        .expect("embedded animation curve")
        .split(',')
        .map(|v| v.trim().parse().expect("curve coordinate"))
        .collect();
    let [x1, y1, x2, y2]: [f32; 4] = points.try_into().expect("four curve coordinates");
    Box::new(move |progress| {
        let curve = |t: f32, a: f32, b: f32| {
            3. * (1. - t).powi(2) * t * a + 3. * (1. - t) * t * t * b + t.powi(3)
        };
        let (mut low, mut high) = (0., 1.);
        for _ in 0..20 {
            let mid = (low + high) / 2.;
            if curve(mid, x1, x2) < progress {
                low = mid;
            } else {
                high = mid;
            }
        }
        curve((low + high) / 2., y1, y2)
    })
}

/// Numeric shortcut and status columns keep their digit advances.
pub fn tabular_figures() -> gpui::FontFeatures {
    gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
}
