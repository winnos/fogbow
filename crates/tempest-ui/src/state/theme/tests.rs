use super::*;
use serde_json::Value;

#[test]
fn checkbox_stays_visible_on_a_selected_row() {
    let mut failures = Vec::new();
    for appearance in [Appearance::Dark, Appearance::Light] {
        let theme = Theme::load(appearance).unwrap();
        let c = &theme.color;
        let unchecked = c.checkbox_colors(false, true);
        let disabled = c.checkbox_colors(false, false);
        let checked = c.checkbox_colors(true, true);
        let checked_fill = checked.fill.unwrap();
        for (surface, background) in [
            ("selected", c.fill_selected),
            ("normal", c.surface_chrome),
            ("hovered", c.fill_hover),
        ] {
            for (part, foreground) in [
                ("unchecked border", unchecked.border),
                ("disabled border", disabled.border),
                ("checked border", checked.border),
                ("checked fill", checked_fill),
            ] {
                let ratio = contrast_ratio(foreground, background);
                if ratio < 3. {
                    failures.push(format!(
                        "{appearance:?} {part} on {surface}: {ratio:.2} < 3"
                    ));
                }
            }
        }
        let ratio = contrast_ratio(checked.glyph, checked_fill);
        if ratio < 4.5 {
            failures.push(format!(
                "{appearance:?} checked glyph on fill: {ratio:.2} < 4.5"
            ));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn a_disabled_checked_checkbox_uses_the_dimmed_palette() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        let theme = Theme::load(appearance).unwrap();
        let c = &theme.color;
        let checked = c.checkbox_colors(true, false);
        assert_eq!(
            (checked.fill, checked.glyph, checked.border),
            (
                Some(c.fill_selected),
                c.text_disabled,
                c.checkbox_border_disabled
            ),
            "{appearance:?}"
        );
    }
}

#[test]
fn completion_tokens_match_the_approved_delta() {
    for (appearance, fill, outline) in [
        (Appearance::Dark, "#2C2440", "#B79AF2"),
        (Appearance::Light, "#F0EAF9", "#6A40C4"),
    ] {
        let theme = Theme::load(appearance).unwrap();
        assert_eq!(
            theme.color.editor_snippet_placeholder,
            Color::parse(fill).unwrap()
        );
        assert_eq!(
            theme.color.editor_snippet_placeholder_active,
            Color::parse(outline).unwrap()
        );
    }
    let scales = Scales::load().unwrap();
    assert_eq!(scales.metric.completion_width_min, 280.);
    assert_eq!(scales.metric.completion_width_max, 480.);
    assert_eq!(scales.metric.completion_row_height, 22.);
    assert_eq!(scales.metric.completion_max_rows, 10.);
    assert_eq!(scales.metric.completion_kind_icon, 14.);
    assert_eq!(scales.metric.completion_detail_gap, 24.);
    assert_eq!(scales.metric.completion_doc_width, 360.);
    assert_eq!(scales.motion.completion_accept_wait_ms, 300.);
}

#[test]
fn completion_pairs_are_listed() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        let theme = Theme::load(appearance).unwrap();
        let pairs = theme.contrast_pairs();
        let has = |fg, bg, minimum| {
            let pair = pairs
                .iter()
                .find(|p| p.foreground == fg && p.background == bg && p.minimum == minimum)
                .unwrap_or_else(|| panic!("{fg} on {bg} at {minimum}"));
            assert!(
                pair.ratio >= minimum,
                "{appearance:?}: {fg} on {bg}: {} < {minimum}",
                pair.ratio
            );
            pair.ratio
        };
        let placeholder = "editor.snippet-placeholder";
        let lowest = std::iter::once("text.primary")
            .chain(theme.syntax.entries().map(|(name, _)| name))
            .map(|fg| has(fg, placeholder, 4.5))
            .min_by(f64::total_cmp)
            .unwrap();
        eprintln!("{appearance:?}: lowest snippet text ratio {lowest:.6} >= 4.5");
        for foreground in [
            "editor.caret",
            "editor.caret-secondary",
            "diag.error",
            "diag.warning",
            "diag.info",
            "diag.hint",
        ] {
            has(foreground, placeholder, 3.);
        }
        for background in [
            placeholder,
            "editor.selection",
            "editor.selection-secondary",
            "surface.editor",
            "editor.current-line",
        ] {
            has("editor.snippet-placeholder-active", background, 3.);
        }
        for background in ["surface.raised", "fill.selected"] {
            has("picker.match", background, 4.5);
            has("text.primary", background, 4.5);
            for foreground in [
                "string",
                "text.secondary",
                "file.default",
                "folder",
                "type",
                "keyword",
                "function",
                "property",
                "constant",
                "variable",
            ] {
                has(foreground, background, 3.);
            }
        }
        has("text.muted", "surface.raised", 4.5);
        has("text.secondary", "fill.selected", 4.5);
        for (background, minimum) in [
            ("surface.editor", 1.10),
            ("editor.current-line", 1.05),
            ("editor.selection", 1.05),
        ] {
            let ratio = has(placeholder, background, minimum);
            eprintln!("{appearance:?}: {placeholder} vs {background}: {ratio:.6} >= {minimum}");
        }
    }
}

#[test]
fn language_feature_pairs_are_listed() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        let theme = Theme::load(appearance).unwrap();
        let pairs = theme.contrast_pairs();
        let has = |fg, bg, minimum| {
            assert!(
                pairs
                    .iter()
                    .any(|p| p.foreground == fg && p.background == bg && p.minimum == minimum),
                "{fg} on {bg} at {minimum}"
            );
        };
        for background in [
            "editor.usage-read",
            "editor.usage-write",
            "hover.code-background",
        ] {
            for foreground in
                std::iter::once("text.primary").chain(theme.syntax.entries().map(|(name, _)| name))
            {
                has(foreground, background, 4.5);
            }
        }
        for background in ["editor.usage-read", "editor.usage-write"] {
            for foreground in [
                "editor.caret",
                "editor.caret-secondary",
                "diag.error",
                "diag.warning",
                "diag.info",
                "diag.hint",
            ] {
                has(foreground, background, 3.);
            }
        }
        has("hover.link", "surface.raised", 4.5);
        for foreground in ["diag.error", "diag.warning", "diag.info"] {
            has(foreground, "surface.editor", 3.);
        }
        for foreground in [
            "type", "keyword", "function", "property", "constant", "variable",
        ] {
            for background in ["surface.raised", "fill.selected"] {
                has(foreground, background, 3.);
            }
        }
        for (foreground, background, minimum) in [
            ("editor.usage-write", "editor.usage-read", 1.05),
            ("editor.usage-read", "surface.editor", 1.10),
            ("editor.usage-write", "surface.editor", 1.10),
            ("hover.code-background", "surface.raised", 1.05),
        ] {
            has(foreground, background, minimum);
            let pair = pairs
                .iter()
                .find(|p| {
                    p.foreground == foreground && p.background == background && p.minimum == minimum
                })
                .unwrap();
            eprintln!(
                "{appearance:?}: {foreground} on {background}: {:.6} >= {minimum}",
                pair.ratio
            );
        }
        let lowest = pairs
            .iter()
            .filter(|p| {
                p.minimum == 4.5
                    && [
                        "editor.usage-read",
                        "editor.usage-write",
                        "hover.code-background",
                    ]
                    .contains(&p.background)
            })
            .map(|p| p.ratio)
            .min_by(f64::total_cmp)
            .unwrap();
        eprintln!("{appearance:?}: lowest language text ratio {lowest:.6} >= 4.5");
    }
}

fn sources() -> [&'static str; 3] {
    [
        Theme::source(Appearance::Dark),
        Theme::source(Appearance::Light),
        Scales::SOURCE,
    ]
}
fn key_paths(value: &Value, prefix: &str) -> Vec<String> {
    let mut paths = Vec::new();
    if let Some(object) = value.as_object() {
        for (key, child) in object {
            let path = format!("{prefix}/{key}");
            paths.push(path.clone());
            paths.extend(key_paths(child, &path));
        }
    }
    paths.sort();
    paths
}
fn valid(index: usize, value: Value) -> bool {
    if index == 2 {
        serde_json::from_value::<Scales>(value).is_ok()
    } else {
        serde_json::from_value::<Theme>(value).is_ok()
    }
}
#[test]
fn both_themes_parse_and_have_identical_key_sets() {
    Theme::load(Appearance::Dark).unwrap();
    Theme::load(Appearance::Light).unwrap();
    Scales::load().unwrap();
    let dark: Value = serde_json::from_str(sources()[0]).unwrap();
    let light: Value = serde_json::from_str(sources()[1]).unwrap();
    assert_eq!(key_paths(&dark, ""), key_paths(&light, ""));
}

#[test]
fn fold_tokens_match_the_approved_delta() {
    for (appearance, expected) in [
        (
            Appearance::Dark,
            ["#3D4A5E", "#EDF1F8", "#A4B1C6", "#DBE5F5"],
        ),
        (
            Appearance::Light,
            ["#CBD3DE", "#253245", "#4E5B70", "#273752"],
        ),
    ] {
        let theme = Theme::load(appearance).unwrap();
        let colors = &theme.color;
        assert_eq!(
            [
                colors.editor_fold_placeholder,
                colors.editor_fold_placeholder_text,
                colors.editor_fold_chevron,
                colors.editor_fold_chevron_hover,
            ],
            expected.map(|color| Color::parse(color).unwrap())
        );
        assert_eq!(
            theme
                .contrast_pairs()
                .iter()
                .filter(|pair| {
                    pair.foreground.starts_with("editor.fold-")
                        || pair.background.starts_with("editor.fold-")
                })
                .count(),
            28 // Includes both chevron inks on the paused-line fill.
        );
    }
    let scales = Scales::load().unwrap();
    assert_eq!(scales.metric.fold_chevron_size, 14.);
    assert_eq!(scales.metric.fold_placeholder_pad_x, 4.);
    assert_eq!(scales.metric.fold_placeholder_gap, 6.);
    assert_eq!(scales.metric.fold_placeholder_closer_gap, 4.);
}

#[test]
fn unknown_or_missing_token_key_fails_to_load() {
    for (index, source) in sources().into_iter().enumerate() {
        let original: Value = serde_json::from_str(source).unwrap();
        assert!(valid(index, original.clone()));
        for path in key_paths(&original, "") {
            let (parent, key) = path.rsplit_once('/').unwrap();
            let mut missing = original.clone();
            missing
                .pointer_mut(parent)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(key);
            assert!(!valid(index, missing), "accepted missing {path}");
            let mut unknown = original.clone();
            unknown
                .pointer_mut(parent)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert("unexpected-token".into(), Value::Null);
            assert!(!valid(index, unknown), "accepted unknown field at {parent}");
        }
    }
}
#[test]
fn every_listed_contrast_pair_meets_its_minimum() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        for pair in Theme::load(appearance).unwrap().contrast_pairs() {
            assert!(
                pair.ratio >= pair.minimum,
                "{appearance:?}: {} on {}: {:.3} < {}",
                pair.foreground,
                pair.background,
                pair.ratio,
                pair.minimum
            );
        }
    }
}
#[test]
fn syntax_lookup_uses_longest_prefix_and_falls_back_to_variable() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        let theme = Theme::load(appearance).unwrap();
        let syntax = &theme.syntax;
        assert_eq!(
            syntax.color_for("@string.special.key.extra"),
            syntax.string_special_key.color
        );
        assert_eq!(syntax.color_for("function.unknown"), syntax.function.color);
        assert_eq!(
            syntax.color_for("unrecognised.capture"),
            syntax.variable.color
        );
    }
}
#[test]
fn shadow_strings_parse_to_offset_blur_colour_ring() {
    let dark = Theme::load(Appearance::Dark).unwrap();
    assert_eq!(
        dark.shadow.popover,
        Shadow {
            offset: [0., 8.],
            blur: 24.,
            color: Color::parse("#00000073").unwrap(),
            ring: Ring {
                width: 1.,
                color: Color::parse("#2B313D").unwrap()
            }
        }
    );
    let light = Theme::load(Appearance::Light).unwrap();
    assert_eq!(light.shadow.dialog.offset, [0., 16.]);
    assert_eq!(light.shadow.dialog.blur, 48.);
    assert_eq!(light.shadow.dialog.ring.width, 1.);
    assert_eq!(
        light.shadow.dialog.ring.color,
        Color::parse("#AEB7C6").unwrap()
    );
    for invalid in [
        "0 8px 24px #00000073",
        "0 8px -1px #00000073, 0 0 0 1px #2B313D",
        "0 NaN 24px #00000073, 0 0 0 1px #2B313D",
    ] {
        assert!(Shadow::parse(invalid).is_err());
    }
}

#[test]
fn secondary_caret_and_occurrence_pairs_are_listed() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        let pairs = Theme::load(appearance).unwrap().contrast_pairs();
        let has = |fg, bg, minimum| {
            pairs
                .iter()
                .any(|p| p.foreground == fg && p.background == bg && p.minimum == minimum)
        };
        for foreground in ["editor.caret", "editor.caret-secondary"] {
            for background in [
                "surface.editor",
                "editor.current-line",
                "editor.selection",
                "editor.selection-secondary",
                "editor.occurrence",
            ] {
                assert!(
                    has(foreground, background, 3.),
                    "{foreground} on {background}"
                );
            }
        }
        for (foreground, background) in [
            ("editor.occurrence-border", "surface.editor"),
            ("editor.occurrence-border", "editor.current-line"),
            ("editor.caret-secondary", "editor.caret"),
        ] {
            assert!(
                has(foreground, background, 1.5),
                "{foreground} on {background}"
            );
        }
        let comment = pairs
            .iter()
            .find(|p| p.foreground == "comment" && p.background == "editor.selection-secondary")
            .unwrap();
        eprintln!(
            "{appearance:?} comment on secondary selection: {:.6}",
            comment.ratio
        );
    }
}

#[test]
fn find_match_pairs_are_listed() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        let theme = Theme::load(appearance).unwrap();
        let pairs = theme.contrast_pairs();
        let has = |fg, bg, minimum| {
            pairs
                .iter()
                .any(|p| p.foreground == fg && p.background == bg && p.minimum == minimum)
        };
        for background in [
            "editor.find-match",
            "editor.find-match-current",
            "editor.find-scope",
        ] {
            for foreground in
                std::iter::once("text.primary").chain(theme.syntax.entries().map(|(name, _)| name))
            {
                assert!(
                    has(foreground, background, 4.5),
                    "{foreground} on {background}"
                );
            }
            for foreground in ["editor.caret", "editor.caret-secondary"] {
                assert!(
                    has(foreground, background, 3.),
                    "{foreground} on {background}"
                );
            }
        }
        for background in [
            "surface.editor",
            "editor.current-line",
            "editor.selection",
            "editor.selection-inactive",
            "editor.selection-secondary",
            "editor.occurrence",
            "editor.find-match",
            "editor.find-match-current",
            "editor.find-scope",
        ] {
            assert!(
                has("editor.find-match-current-border", background, 3.),
                "outline on {background}"
            );
        }
        assert!(has("editor.find-match-current", "editor.find-match", 1.05));
        let text_min = pairs
            .iter()
            .filter(|p| p.minimum == 4.5 && p.background.starts_with("editor.find-"))
            .map(|p| p.ratio)
            .min_by(f64::total_cmp)
            .unwrap();
        let separation = pairs
            .iter()
            .find(|p| {
                p.foreground == "editor.find-match-current" && p.background == "editor.find-match"
            })
            .unwrap()
            .ratio;
        eprintln!(
            "{appearance:?}: lowest find text ratio {text_min:.6} (minimum 4.5); fill separation {separation:.6} (minimum 1.05)"
        );
    }
}
#[test]
fn every_terminal_ansi_colour_has_the_approved_contrast_floor() {
    let names = [
        "black",
        "red",
        "green",
        "yellow",
        "blue",
        "magenta",
        "cyan",
        "white",
        "bright-black",
        "bright-red",
        "bright-green",
        "bright-yellow",
        "bright-blue",
        "bright-magenta",
        "bright-cyan",
        "bright-white",
    ];
    for appearance in [Appearance::Dark, Appearance::Light] {
        let theme = Theme::load(appearance).unwrap();
        let pairs = theme.contrast_pairs();
        for name in names {
            let key = format!("terminal.ansi.{name}");
            let mut matches = pairs
                .iter()
                .filter(|pair| pair.foreground == key && pair.background == "surface.editor");
            let pair = matches.next().expect(&key);
            assert!(matches.next().is_none(), "duplicate pair for {key}");
            let expected = if match appearance {
                Appearance::Dark => matches!(name, "black" | "bright-black"),
                Appearance::Light => matches!(name, "white" | "bright-white"),
            } {
                3.
            } else {
                4.5
            };
            assert_eq!(pair.minimum, expected, "{appearance:?}: {key}");
            assert!(
                pair.ratio >= expected,
                "{appearance:?}: {key} at {:.3}",
                pair.ratio
            );
        }
    }
}

#[test]
fn git_tokens_match_the_approved_delta() {
    assert_eq!(Scales::load().unwrap().metric.vcs_popup_width, 360.);
    let metrics = Scales::load().unwrap().metric;
    assert_eq!(metrics.clone_dialog_width, 520.);
    assert_eq!(metrics.clone_dialog_label_width, 88.);
    assert_eq!(metrics.form_field_height, 28.);
    assert_eq!(metrics.commit_list_width, 320.);
    assert_eq!(metrics.commit_message_min_height, 72.);
    assert_eq!(metrics.commit_checkbox_size, 14.);
    assert_eq!(metrics.commit_preview_min_width, 360.);
    for (appearance, added, modified, deleted, added_fill, removed_fill) in [
        (
            Appearance::Dark,
            "#6FD08F",
            "#6DB6F5",
            "#F47C86",
            "#233632",
            "#392930",
        ),
        (
            Appearance::Light,
            "#227A43",
            "#1F64B8",
            "#C8303F",
            "#D7E6DF",
            "#F2DBDF",
        ),
    ] {
        let theme = Theme::load(appearance).unwrap();
        let pairs = theme.contrast_pairs();
        for (name, ink, hex) in [
            ("git.added", theme.color.git_added, added),
            ("git.modified", theme.color.git_modified, modified),
            ("git.deleted", theme.color.git_deleted, deleted),
        ] {
            assert_eq!(ink, Color::parse(hex).unwrap());
            for background in ["surface.editor", "editor.current-line"] {
                assert!(pairs.iter().any(|p| {
                    p.foreground == name
                        && p.background == background
                        && p.minimum == 3.
                        && p.ratio >= 3.
                }));
            }
        }
        for (name, fill, hex) in [
            (
                "diff.added-background",
                theme.color.diff_added_background,
                added_fill,
            ),
            (
                "diff.removed-background",
                theme.color.diff_removed_background,
                removed_fill,
            ),
        ] {
            assert_eq!(fill, Color::parse(hex).unwrap());
            let has = |foreground, background, minimum| {
                pairs.iter().any(|p| {
                    p.foreground == foreground
                        && p.background == background
                        && p.minimum == minimum
                        && p.ratio >= minimum
                })
            };
            assert!(has("text.primary", name, 4.5));
            for background in ["surface.editor", "surface.overlay"] {
                assert!(has(name, background, 1.05));
            }
        }
    }
    let scale = Scales::load().unwrap();
    assert_eq!(scale.metric.gutter_change_lane, 6.);
    assert_eq!(scale.metric.gutter_change_bar, 3.);
    assert_eq!(scale.metric.hunk_popup_max_rows, 12.);
    assert_eq!(scale.metric.diff_header_height, 28.);
    assert_eq!(scale.metric.diff_number_pad_x, 8.);
    assert_eq!(scale.metric.merge_connector_width, 28.);
    for (appearance, filler) in [
        (Appearance::Dark, "#1D2129"),
        (Appearance::Light, "#EFF0F3"),
    ] {
        let theme = Theme::load(appearance).unwrap();
        assert_eq!(
            theme.color.diff_filler_background,
            Color::parse(filler).unwrap()
        );
        assert!(theme.contrast_pairs().iter().any(|pair| {
            pair.foreground == "diff.filler-background"
                && pair.background == "surface.editor"
                && pair.minimum == 1.05
                && pair.ratio >= pair.minimum
        }));
    }
    for (appearance, conflict, resolved) in [
        (Appearance::Dark, "#382F2A", "#1E2B2B"),
        (Appearance::Light, "#EDE1D5", "#E4EEEA"),
    ] {
        let theme = Theme::load(appearance).unwrap();
        let pairs = theme.contrast_pairs();
        let has = |foreground, background, minimum| {
            pairs.iter().any(|p| {
                p.foreground == foreground
                    && p.background == background
                    && p.minimum == minimum
                    && p.ratio >= minimum
            })
        };
        for (name, color, hex) in [
            (
                "merge.conflict-background",
                theme.color.merge_conflict_background,
                conflict,
            ),
            (
                "merge.resolved-background",
                theme.color.merge_resolved_background,
                resolved,
            ),
        ] {
            assert_eq!(color, Color::parse(hex).unwrap());
            assert!(has("text.primary", name, 4.5));
            assert!(has("editor.line-number-active", name, 4.5));
            assert!(has(name, "surface.editor", 1.05));
        }
        assert!(has("focus.ring", "fill.selected", 3.));
        for fill in ["merge.conflict-background", "fill.hover", "fill.selected"] {
            assert!(has("text.primary", fill, 4.5));
            assert!(has("diag.error", fill, 3.));
        }
        for name in ["git.added", "git.modified", "git.deleted"] {
            assert!(has(name, "fill.selected", 3.));
        }
    }
}

#[test]
fn search_tokens_match_the_approved_delta() {
    let scales = Scales::load().unwrap();
    assert_eq!(scales.metric.find_window_session_height, 28.);
    assert_eq!(scales.metric.find_window_mask_width, 200.);
    assert_eq!(scales.metric.find_window_tab_max_width, 220.);
    assert_eq!(scales.metric.find_window_tree_width, 480.);
    assert_eq!(scales.metric.find_window_preview_min_width, 320.);
    assert_eq!(scales.metric.find_window_preview_context_rows, 10.);
    assert_eq!(scales.metric.usages_popup_width, 560.);
    assert_eq!(scales.metric.search_everywhere_width, 720.);
    assert_eq!(scales.metric.search_everywhere_section_rows, 5.);
    assert_eq!(scales.metric.search_everywhere_tab_height, 30.);
    assert_eq!(scales.motion.find_window_search_delay_ms, 250.);
    assert_eq!(scales.motion.find_window_drain_ms, 32.);
    for (appearance, ink) in [
        (Appearance::Dark, "#66B3FF"),
        (Appearance::Light, "#1A5CB0"),
    ] {
        let theme = Theme::load(appearance).unwrap();
        assert_eq!(theme.color.picker_match, Color::parse(ink).unwrap());
        let pairs = theme.contrast_pairs();
        for fill in ["fill.active", "fill.selected"] {
            assert!(
                pairs.iter().any(|pair| {
                    pair.foreground == "accent.fg"
                        && pair.background == fill
                        && pair.minimum == 3.
                        && pair.ratio >= pair.minimum
                }),
                "{appearance:?}: accent.fg on {fill}"
            );
        }
        for fill in [
            "surface.chrome",
            "fill.selected",
            "fill.selected-inactive",
            "fill.hover",
            "surface.overlay",
        ] {
            assert!(
                pairs.iter().any(|p| {
                    p.foreground == "picker.match"
                        && p.background == fill
                        && p.minimum == 4.5
                        && p.ratio >= p.minimum
                }),
                "{appearance:?}: picker.match on {fill}"
            );
        }
        let expected = match appearance {
            Appearance::Dark => ["#6DB6F5", "#F0A35E", "#B49BF2"],
            Appearance::Light => ["#1F64B8", "#A85A00", "#6A45C9"],
        };
        for ((name, ink), hex) in [
            ("usage.read", theme.color.usage_read),
            ("usage.write", theme.color.usage_write),
            ("usage.import", theme.color.usage_import),
        ]
        .into_iter()
        .zip(expected)
        {
            assert_eq!(ink, Color::parse(hex).unwrap());
            for fill in [
                "surface.chrome",
                "fill.selected",
                "fill.selected-inactive",
                "fill.hover",
                "surface.overlay",
            ] {
                assert!(
                    pairs.iter().any(|pair| {
                        pair.foreground == name
                            && pair.background == fill
                            && pair.minimum == 3.
                            && pair.ratio >= pair.minimum
                    }),
                    "{appearance:?}: {name} on {fill}"
                );
            }
        }
    }
}

#[test]
fn debug_and_test_tokens_match_the_approved_delta() {
    let metrics = Scales::load().unwrap().metric;
    assert_eq!(metrics.gutter_breakpoint_size, 10.);
    assert_eq!(metrics.debug_toolbar_height, 28.);
    assert_eq!(metrics.debug_frames_width, 280.);
    assert_eq!(metrics.debug_tree_indent, 16.);
    assert_eq!(metrics.evaluate_panel_width, 520.);
    assert_eq!(metrics.evaluate_result_max_rows, 8.);
    assert_eq!(metrics.gutter_run_lane, 14.);
    assert_eq!(metrics.gutter_run_icon_size, 12.);
    assert_eq!(metrics.tests_tree_width, 360.);
    for (appearance, enabled, unverified, disabled, paused, arrow) in [
        (
            Appearance::Dark,
            "#FA6378",
            "#FF8C98",
            "#8790A3",
            "#132731",
            "#151920",
        ),
        (
            Appearance::Light,
            "#B82538",
            "#BD2F43",
            "#5D6578",
            "#E4F1EC",
            "#FFFFFF",
        ),
    ] {
        let theme = Theme::load(appearance).unwrap();
        let pairs = theme.contrast_pairs();
        assert_eq!(
            theme.color.editor_paused_line,
            Color::parse(paused).unwrap()
        );
        assert_eq!(
            theme.color.breakpoint_paused_arrow,
            Color::parse(arrow).unwrap()
        );
        let has = |foreground, background, minimum| {
            assert!(
                pairs.iter().any(|pair| pair.foreground == foreground
                    && pair.background == background
                    && pair.minimum == minimum
                    && pair.ratio >= pair.minimum),
                "{appearance:?}: {foreground} on {background}"
            );
        };
        for (name, ink, hex) in [
            (
                "breakpoint.enabled",
                theme.color.breakpoint_enabled,
                enabled,
            ),
            (
                "breakpoint.unverified",
                theme.color.breakpoint_unverified,
                unverified,
            ),
            (
                "breakpoint.disabled",
                theme.color.breakpoint_disabled,
                disabled,
            ),
        ] {
            assert_eq!(ink, Color::parse(hex).unwrap());
            for background in [
                "surface.editor",
                "editor.current-line",
                "editor.paused-line",
            ] {
                has(name, background, 3.);
            }
            has("breakpoint.paused-arrow", name, 3.);
        }
        has("text.primary", "editor.paused-line", 4.5);
        for (ink, _) in theme.syntax.entries() {
            has(ink, "editor.paused-line", 4.5);
        }
        for ink in [
            "editor.caret",
            "editor.caret-secondary",
            "editor.fold-chevron",
            "editor.fold-chevron-hover",
            "diag.error",
            "diag.warning",
            "diag.info",
            "diag.hint",
        ] {
            has(ink, "editor.paused-line", 3.);
        }
        for (background, minimum) in [
            ("surface.editor", 1.10),
            ("editor.current-line", 1.05),
            ("editor.selection", 1.05),
            ("editor.selection-inactive", 1.05),
            ("editor.selection-secondary", 1.025),
            ("editor.selection-secondary-inactive", 1.025),
        ] {
            has("editor.paused-line", background, minimum);
        }
        let expected = match appearance {
            Appearance::Dark => ["#D8C7FF", "#B6DEAA", "#A6B3C8"],
            Appearance::Light => ["#563887", "#345825", "#4F5B70"],
        };
        for ((name, ink), hex) in [
            ("debug.variable-name", theme.color.debug_variable_name),
            ("debug.variable-value", theme.color.debug_variable_value),
            ("debug.variable-type", theme.color.debug_variable_type),
        ]
        .into_iter()
        .zip(expected)
        {
            assert_eq!(ink, Color::parse(hex).unwrap());
            for background in ["surface.chrome", "fill.hover", "fill.selected"] {
                has(name, background, 4.5);
            }
            has(name, "surface.raised", 4.5);
        }
        let expected = match appearance {
            Appearance::Dark => ["#6FD08F", "#F47C86", "#8790A3", "#6DB6F5", "#AFB7C6"],
            Appearance::Light => ["#227A43", "#C8303F", "#5D6578", "#1F64B8", "#434B5C"],
        };
        for ((name, ink), hex) in [
            ("test.passed", theme.color.test_passed),
            ("test.failed", theme.color.test_failed),
            ("test.skipped", theme.color.test_skipped),
            ("test.running", theme.color.test_running),
            ("test.idle", theme.color.test_idle),
        ]
        .into_iter()
        .zip(expected)
        {
            assert_eq!(ink, Color::parse(hex).unwrap());
            for background in [
                "surface.editor",
                "editor.current-line",
                "editor.paused-line",
            ] {
                has(name, background, 3.);
            }
            for background in ["fill.hover", "fill.selected"] {
                has(name, background, 3.);
            }
        }
        let duration = match appearance {
            Appearance::Dark => "#A6B3C8",
            Appearance::Light => "#4F5B70",
        };
        assert_eq!(theme.color.test_duration, Color::parse(duration).unwrap());
        for background in ["surface.editor", "fill.hover", "fill.selected"] {
            has("test.duration", background, 4.5);
        }
    }
}

#[test]
fn window_chrome_tokens_match_the_approved_delta() {
    let scales = Scales::load().unwrap();
    assert_eq!(scales.metric.dock_editor_min_width, 320.);
    assert_eq!(scales.metric.dock_resize_step, 24.);
    assert_eq!(scales.metric.toolbar_project_min_width, 72.);
    assert_eq!(scales.metric.toolbar_vcs_min_width, 64.);
    assert_eq!(scales.metric.welcome_width, 600.);
}

#[test]
fn json_and_breakpoint_tokens_match_the_approved_delta() {
    assert_eq!(
        Scales::load().unwrap().metric.breakpoint_popover_width,
        360.
    );
    for appearance in [Appearance::Dark, Appearance::Light] {
        let theme = Theme::load(appearance).unwrap();
        assert_eq!(
            theme
                .color
                .entries()
                .iter()
                .find(|(key, _)| *key == "status.schema-unavailable")
                .map(|(_, color)| *color),
            Some(theme.color.diag_warning),
        );
        let disabled_border = match appearance {
            Appearance::Dark => "#333B49",
            Appearance::Light => "#E7EBF1",
        };
        assert_eq!(
            theme.color.border_disabled,
            Color::parse(disabled_border).unwrap()
        );
    }
    let metric = Scales::load().unwrap().metric;
    assert_eq!(metric.breadcrumbs_height, 24.);
    assert_eq!(metric.breadcrumbs_crumb_max_width, 180.);
}

#[test]
fn recent_location_metrics_set_a_four_line_preview() {
    let metric = Scales::load().unwrap().metric;
    assert_eq!(metric.recent_locations_width, 680.);
    assert_eq!(metric.recent_locations_snippet_lines, 4.);
}

#[test]
fn paste_history_metrics_set_an_eight_line_preview() {
    let metric = Scales::load().unwrap().metric;
    assert_eq!(metric.paste_history_width, 680.);
    assert_eq!(metric.paste_history_preview_lines, 8.);
}

#[test]
fn debug_console_tokens_match_the_approved_delta() {
    assert_eq!(
        Scales::load().unwrap().metric.debug_console_input_max_lines,
        6.
    );
    for (appearance, expected) in [
        (Appearance::Dark, ["#82BDF7", "#F4B970", "#FF9B9B"]),
        (Appearance::Light, ["#215A94", "#82510B", "#A52638"]),
    ] {
        let theme = Theme::load(appearance).unwrap();
        assert_eq!(
            [
                theme.color.debug_console_input,
                theme.color.debug_console_stderr,
                theme.color.debug_console_error,
            ],
            expected.map(|value| Color::parse(value).unwrap()),
        );
    }
}

#[test]
fn indent_guide_tokens_match_the_approved_delta() {
    for (appearance, expected) in [
        (Appearance::Dark, ["#2B313E", "#465066"]),
        (Appearance::Light, ["#E1E5EC", "#AEB7C6"]),
    ] {
        let colors = Theme::load(appearance).unwrap().color;
        assert_eq!(
            [
                colors.editor_indent_guide,
                colors.editor_indent_guide_active
            ],
            expected.map(|value| Color::parse(value).unwrap()),
        );
    }
}

#[test]
fn editor_group_splitter_tokens_match_the_squall_ramps() {
    for (appearance, expected) in [
        (Appearance::Dark, ["#20252E", "#465066"]),
        (Appearance::Light, ["#E1E5EC", "#AEB7C6"]),
    ] {
        let colors = Theme::load(appearance).unwrap().color;
        assert_eq!(
            [
                colors.editor_group_splitter,
                colors.editor_group_splitter_hover,
            ],
            expected.map(|value| Color::parse(value).unwrap()),
        );
    }
}

#[test]
fn sticky_tokens_match_the_approved_delta() {
    for (appearance, expected) in [
        (Appearance::Dark, ["#101319", "#212733", "#465066"]),
        (Appearance::Light, ["#FCFDFE", "#E2E6ED", "#AEB7C6"]),
    ] {
        let theme = Theme::load(appearance).unwrap();
        let colors = &theme.color;
        assert_eq!(
            [
                colors.editor_sticky_background,
                colors.editor_sticky_hover,
                colors.editor_sticky_separator
            ],
            expected.map(|value| Color::parse(value).unwrap()),
        );
        let pairs = theme.contrast_pairs();
        for (foreground, background) in [
            ("text.primary", "editor.sticky-background"),
            ("text.secondary", "editor.sticky-background"),
            ("editor.line-number", "editor.sticky-background"),
            ("text.primary", "editor.sticky-hover"),
            ("text.secondary", "editor.sticky-hover"),
        ] {
            assert!(
                pairs.iter().any(|pair| pair.foreground == foreground
                    && pair.background == background
                    && pair.minimum == 4.5
                    && pair.ratio >= pair.minimum),
                "{foreground} on {background} in {appearance:?}"
            );
        }
    }
}

#[test]
fn squall_scales_include_the_history_list_width() {
    assert_eq!(Scales::load().unwrap().metric.history_list_width, 300.);
}

#[test]
fn squall_scales_include_the_install_notice_card_width() {
    assert_eq!(Scales::load().unwrap().metric.notice_card_width, 320.);
}

#[test]
fn vcs_tokens_match_the_approved_delta() {
    let metric = Scales::load().unwrap().metric;
    assert_eq!(
        [
            metric.git_log_lane_width,
            metric.git_log_dot_radius,
            metric.git_log_lane_cap,
            metric.gutter_annotate_author_chars,
            metric.gutter_annotate_pad,
        ],
        [12., 3., 12., 12., 8.],
    );
    for (appearance, expected) in [
        (
            Appearance::Dark,
            [
                "#719FDC", "#BB8CCF", "#79BA87", "#D5AF65", "#E97985", "#63B7B8", "#F2D04B",
                "#A9DA8C", "#7CC3F7", "#C4A7FF", "#A7D7FF", "#97C7EF", "#87B7E0", "#77A6CF",
                "#6894BA", "#354351", "#2D3946", "#26313D", "#202934", "#1C232C",
            ],
        ),
        (
            Appearance::Light,
            [
                "#365FAB", "#754485", "#32633C", "#865F12", "#AC283D", "#1A7475", "#785107",
                "#276B33", "#1D5FB0", "#6B3FD1", "#255681", "#355E86", "#406487", "#47688A",
                "#4D6C8D", "#CBD7E2", "#D6DEE7", "#DEE4EB", "#E5EAF0", "#ECF0F4",
            ],
        ),
    ] {
        let color = Theme::load(appearance).unwrap().color;
        assert_eq!(
            [
                color.git_graph_lane_1,
                color.git_graph_lane_2,
                color.git_graph_lane_3,
                color.git_graph_lane_4,
                color.git_graph_lane_5,
                color.git_graph_lane_6,
                color.git_ref_head,
                color.git_ref_branch,
                color.git_ref_remote,
                color.git_ref_tag,
                color.annotate_age_1,
                color.annotate_age_2,
                color.annotate_age_3,
                color.annotate_age_4,
                color.annotate_age_5,
                color.annotate_tint_1,
                color.annotate_tint_2,
                color.annotate_tint_3,
                color.annotate_tint_4,
                color.annotate_tint_5,
            ],
            expected.map(|value| Color::parse(value).unwrap()),
        );
    }
}

#[test]
fn coverage_gutter_tokens_are_defined_in_both_themes() {
    assert_eq!(Scales::load().unwrap().metric.coverage_lane_width, 4.);
    for (appearance, values) in [
        (Appearance::Dark, ["#58B376", "#D9AC57", "#E67D88"]),
        (Appearance::Light, ["#218345", "#996800", "#BC404C"]),
    ] {
        let theme = Theme::load(appearance).unwrap();
        let entries = theme.color.entries();
        for (key, expected) in ["coverage.covered", "coverage.partial", "coverage.uncovered"]
            .into_iter()
            .zip(values)
        {
            assert_eq!(
                entries
                    .iter()
                    .find_map(|(name, color)| (*name == key).then_some(*color)),
                Some(Color::parse(expected).unwrap()),
            );
        }
    }
}
