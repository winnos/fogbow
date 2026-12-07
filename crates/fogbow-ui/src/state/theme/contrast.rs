use super::{Appearance, Color, Theme};

pub fn contrast_ratio(a: Color, b: Color) -> f64 {
    fn luminance(color: Color) -> f64 {
        assert_eq!(color.0[3], 255, "contrast pairs require opaque colours");
        let channel = |byte: u8| {
            let s = f64::from(byte) / 255.;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(color.0[0]) + 0.7152 * channel(color.0[1]) + 0.0722 * channel(color.0[2])
    }
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
pub struct ContrastPair {
    pub foreground: &'static str,
    pub background: &'static str,
    pub ratio: f64,
    pub minimum: f64,
}
impl Theme {
    pub fn contrast_pairs(&self) -> Vec<ContrastPair> {
        let colors = self.color.entries();
        let color = |name| {
            colors
                .iter()
                .find(|(key, _)| *key == name)
                .expect("known contrast token")
                .1
        };
        let mut pairs = Vec::new();
        let mut add = |foreground, a, background, b, minimum| {
            pairs.push(ContrastPair {
                foreground,
                background,
                ratio: contrast_ratio(a, b),
                minimum,
            })
        };
        let surfaces = [
            "surface.chrome",
            "surface.editor",
            "surface.raised",
            "surface.overlay",
            "fill.hover",
            "fill.active",
            "fill.selected",
        ];
        for foreground in ["text.primary", "text.secondary", "text.muted"] {
            for (index, &background) in surfaces.iter().enumerate() {
                if (foreground == "text.secondary" && background == "fill.active")
                    || (foreground == "text.muted" && index >= 5)
                {
                    continue;
                }
                add(
                    foreground,
                    color(foreground),
                    background,
                    color(background),
                    4.5,
                );
            }
        }
        for background in ["accent.base", "accent.hover", "accent.pressed"] {
            add(
                "text.on-accent",
                color("text.on-accent"),
                background,
                color(background),
                4.5,
            );
        }
        for background in &surfaces[..3] {
            add(
                "accent.fg",
                color("accent.fg"),
                background,
                color(background),
                4.5,
            );
        }
        for (foreground, background) in [
            ("editor.line-number", "surface.editor"),
            ("editor.line-number-active", "editor.current-line"),
            ("status.ready", "surface.chrome"),
            ("diag.error", "surface.chrome"),
            ("editor.inlay-hint", "editor.inlay-hint-background"),
        ] {
            add(
                foreground,
                color(foreground),
                background,
                color(background),
                4.5,
            );
        }
        let fold_fill = "editor.fold-placeholder";
        let fold_ink = "editor.fold-placeholder-text";
        let fill = self.color.editor_fold_placeholder;
        let ink = self.color.editor_fold_placeholder_text;
        let band = "editor.current-line";
        let selection = "editor.selection";
        let editor = "surface.editor";
        add(fold_ink, ink, fold_fill, fill, 4.5);
        for background in [band, selection] {
            add(fold_ink, ink, background, color(background), 4.5);
        }
        for (diagnostic, tint, selected_tint) in [
            (
                "diag.error",
                "editor.fold-placeholder[error]",
                "editor.fold-placeholder[error][selected]",
            ),
            (
                "diag.warning",
                "editor.fold-placeholder[warning]",
                "editor.fold-placeholder[warning][selected]",
            ),
            (
                "diag.info",
                "editor.fold-placeholder[info]",
                "editor.fold-placeholder[info][selected]",
            ),
            (
                "diag.hint",
                "editor.fold-placeholder[hint]",
                "editor.fold-placeholder[hint][selected]",
            ),
        ] {
            let tinted_fill = self.color.fold_placeholder_tinted(color(diagnostic));
            add(fold_ink, ink, tint, tinted_fill, 4.5);
            add(fold_ink, ink, selected_tint, tinted_fill, 4.5);
            add(tint, tinted_fill, selection, color(selection), 1.05);
        }
        for (name, chevron) in [
            ("editor.fold-chevron", self.color.editor_fold_chevron),
            (
                "editor.fold-chevron-hover",
                self.color.editor_fold_chevron_hover,
            ),
        ] {
            for background in [editor, band, selection] {
                add(name, chevron, background, color(background), 3.);
            }
        }
        for (background, minimum) in [
            (editor, 1.10),
            (band, 1.05),
            (selection, 1.05),
            ("editor.find-match", 1.05),
            ("editor.snippet-placeholder", 1.05),
        ] {
            add(fold_fill, fill, background, color(background), minimum);
        }
        for foreground in ["diag.error", "diag.warning", "diag.info", "diag.hint"] {
            for background in ["surface.raised", "surface.editor"] {
                add(
                    foreground,
                    color(foreground),
                    background,
                    color(background),
                    4.5,
                );
            }
        }
        for foreground in ["file.ts", "file.tsx", "file.js", "file.json", "folder"] {
            for background in ["surface.chrome", "fill.selected"] {
                add(
                    foreground,
                    color(foreground),
                    background,
                    color(background),
                    3.,
                );
            }
        }
        for background in ["surface.chrome", "surface.editor", "surface.overlay"] {
            add(
                "focus.ring",
                color("focus.ring"),
                background,
                color(background),
                3.,
            );
        }
        for foreground in ["editor.caret", "editor.caret-secondary"] {
            for background in [
                "surface.editor",
                "editor.current-line",
                "editor.selection",
                "editor.selection-secondary",
                "editor.occurrence",
            ] {
                add(
                    foreground,
                    color(foreground),
                    background,
                    color(background),
                    3.,
                );
            }
        }
        for (foreground, background) in [
            ("editor.occurrence-border", "surface.editor"),
            ("editor.occurrence-border", "editor.current-line"),
            ("editor.caret-secondary", "editor.caret"),
        ] {
            add(
                foreground,
                color(foreground),
                background,
                color(background),
                1.5,
            );
        }
        for background in ["editor.selection-secondary", "editor.occurrence"] {
            add(
                "text.primary",
                color("text.primary"),
                background,
                color(background),
                4.5,
            );
        }
        add(
            "border.strong",
            color("border.strong"),
            "surface.overlay",
            color("surface.overlay"),
            1.5,
        );
        for background in ["surface.raised", "fill.selected"] {
            add(
                "picker.match",
                color("picker.match"),
                background,
                color(background),
                4.5,
            );
        }
        add(
            "picker.match-disabled",
            color("picker.match-disabled"),
            "surface.raised",
            color("surface.raised"),
            3.,
        );
        add(
            "text.primary",
            color("text.primary"),
            "surface.raised",
            color("surface.raised"),
            3.,
        );
        for (name, foreground) in self.syntax.entries() {
            for background in [
                "surface.editor",
                "editor.current-line",
                "editor.selection",
                "editor.selection-secondary",
                "editor.occurrence",
            ] {
                add(name, foreground, background, color(background), 4.5);
            }
        }
        for background in [
            "editor.find-match",
            "editor.find-match-current",
            "editor.find-scope",
        ] {
            add(
                "text.primary",
                color("text.primary"),
                background,
                color(background),
                4.5,
            );
            for (name, foreground) in self.syntax.entries() {
                add(name, foreground, background, color(background), 4.5);
            }
            for foreground in ["editor.caret", "editor.caret-secondary"] {
                add(
                    foreground,
                    color(foreground),
                    background,
                    color(background),
                    3.,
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
            add(
                "editor.find-match-current-border",
                color("editor.find-match-current-border"),
                background,
                color(background),
                3.,
            );
        }
        add(
            "editor.find-match-current",
            color("editor.find-match-current"),
            "editor.find-match",
            color("editor.find-match"),
            1.05,
        );
        for background in [
            "editor.usage-read",
            "editor.usage-write",
            "hover.code-background",
        ] {
            add(
                "text.primary",
                color("text.primary"),
                background,
                color(background),
                4.5,
            );
            for (name, foreground) in self.syntax.entries() {
                add(name, foreground, background, color(background), 4.5);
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
                add(
                    foreground,
                    color(foreground),
                    background,
                    color(background),
                    3.,
                );
            }
        }
        add(
            "hover.link",
            color("hover.link"),
            "surface.raised",
            color("surface.raised"),
            4.5,
        );
        for foreground in ["diag.error", "diag.warning", "diag.info"] {
            add(
                foreground,
                color(foreground),
                "surface.editor",
                color("surface.editor"),
                3.,
            );
        }
        for name in [
            "type", "keyword", "function", "property", "constant", "variable",
        ] {
            for background in ["surface.raised", "fill.selected"] {
                add(
                    name,
                    self.syntax.color_for(name),
                    background,
                    color(background),
                    3.,
                );
            }
        }
        for (foreground, background, minimum) in [
            ("editor.usage-write", "editor.usage-read", 1.05),
            ("editor.usage-read", "surface.editor", 1.10),
            ("editor.usage-write", "surface.editor", 1.10),
            ("hover.code-background", "surface.raised", 1.05),
        ] {
            add(
                foreground,
                color(foreground),
                background,
                color(background),
                minimum,
            );
        }
        let placeholder = "editor.snippet-placeholder";
        add(
            "text.primary",
            color("text.primary"),
            placeholder,
            color(placeholder),
            4.5,
        );
        for (name, foreground) in self.syntax.entries() {
            add(name, foreground, placeholder, color(placeholder), 4.5);
        }
        for foreground in [
            "editor.caret",
            "editor.caret-secondary",
            "diag.error",
            "diag.warning",
            "diag.info",
            "diag.hint",
        ] {
            add(
                foreground,
                color(foreground),
                placeholder,
                color(placeholder),
                3.,
            );
        }
        for background in [
            placeholder,
            "editor.selection",
            "editor.selection-secondary",
            "surface.editor",
            "editor.current-line",
        ] {
            add(
                "editor.snippet-placeholder-active",
                color("editor.snippet-placeholder-active"),
                background,
                color(background),
                3.,
            );
        }
        for background in ["surface.raised", "fill.selected"] {
            add(
                "string",
                self.syntax.string.color,
                background,
                color(background),
                3.,
            );
            for foreground in ["text.secondary", "file.default", "folder"] {
                add(
                    foreground,
                    color(foreground),
                    background,
                    color(background),
                    3.,
                );
            }
        }
        for (background, minimum) in [
            ("surface.editor", 1.10),
            ("editor.current-line", 1.05),
            ("editor.selection", 1.05),
        ] {
            add(
                placeholder,
                color(placeholder),
                background,
                color(background),
                minimum,
            );
        }
        for (foreground, value) in colors {
            if !foreground.starts_with("terminal.ansi.") {
                continue;
            }
            let minimum = match (self.appearance, foreground) {
                (Appearance::Dark, "terminal.ansi.black" | "terminal.ansi.bright-black")
                | (Appearance::Light, "terminal.ansi.white" | "terminal.ansi.bright-white") => 3.,
                _ => 4.5,
            };
            add(
                foreground,
                value,
                "surface.editor",
                self.color.surface_editor,
                minimum,
            );
        }
        for (foreground, ink) in [
            ("git.added", self.color.git_added),
            ("git.modified", self.color.git_modified),
            ("git.deleted", self.color.git_deleted),
        ] {
            for surface in ["surface.editor", "editor.current-line"] {
                add(foreground, ink, surface, color(surface), 3.);
            }
        }
        for (name, fill) in [
            ("diff.added-background", self.color.diff_added_background),
            (
                "diff.removed-background",
                self.color.diff_removed_background,
            ),
        ] {
            add("text.primary", self.color.text_primary, name, fill, 4.5);
            for background in ["surface.editor", "surface.overlay"] {
                add(name, fill, background, color(background), 1.05);
            }
        }
        add(
            "diff.filler-background",
            self.color.diff_filler_background,
            "surface.editor",
            self.color.surface_editor,
            1.05,
        );
        for (background, fill) in [
            ("diff.added-background", self.color.diff_added_background),
            (
                "diff.removed-background",
                self.color.diff_removed_background,
            ),
        ] {
            add(
                "editor.line-number-active",
                self.color.editor_line_number_active,
                background,
                fill,
                4.5,
            );
        }
        for (name, fill) in [
            (
                "merge.conflict-background",
                self.color.merge_conflict_background,
            ),
            (
                "merge.resolved-background",
                self.color.merge_resolved_background,
            ),
        ] {
            add("text.primary", self.color.text_primary, name, fill, 4.5);
            add(
                "editor.line-number-active",
                self.color.editor_line_number_active,
                name,
                fill,
                4.5,
            );
            add(
                name,
                fill,
                "surface.editor",
                self.color.surface_editor,
                1.05,
            );
        }
        for (name, fill) in [
            ("fill.selected", self.color.fill_selected),
            ("fill.hover", self.color.fill_hover),
        ] {
            add("text.primary", self.color.text_primary, name, fill, 4.5);
            add("diag.error", self.color.diag_error, name, fill, 3.);
        }
        add(
            "diag.error",
            self.color.diag_error,
            "merge.conflict-background",
            self.color.merge_conflict_background,
            3.,
        );
        for (name, ink) in [
            ("git.added", self.color.git_added),
            ("git.modified", self.color.git_modified),
            ("git.deleted", self.color.git_deleted),
        ] {
            add(name, ink, "fill.selected", self.color.fill_selected, 3.);
        }
        add(
            "focus.ring",
            self.color.focus_ring,
            "fill.selected",
            self.color.fill_selected,
            3.,
        );
        add(
            "diag.error",
            self.color.diag_error,
            "surface.overlay",
            self.color.surface_overlay,
            4.5,
        );
        for (name, ink) in [
            ("git.added", self.color.git_added),
            ("git.modified", self.color.git_modified),
            ("git.deleted", self.color.git_deleted),
            ("diag.error", self.color.diag_error),
            ("text.muted", self.color.text_muted),
        ] {
            add(name, ink, "surface.chrome", self.color.surface_chrome, 3.);
            add(name, ink, "fill.selected", self.color.fill_selected, 3.);
        }
        for (background, fill) in [
            ("surface.chrome", self.color.surface_chrome),
            ("fill.selected-inactive", self.color.fill_selected_inactive),
            ("fill.hover", self.color.fill_hover),
        ] {
            add(
                "picker.match",
                self.color.picker_match,
                background,
                fill,
                4.5,
            );
        }
        for (name, ink) in [
            ("git.added", self.color.git_added),
            ("git.deleted", self.color.git_deleted),
        ] {
            add(
                name,
                ink,
                "fill.selected-inactive",
                self.color.fill_selected_inactive,
                3.,
            );
            add(name, ink, "fill.hover", self.color.fill_hover, 3.);
        }
        for (name, ink) in [
            ("usage.read", self.color.usage_read),
            ("usage.write", self.color.usage_write),
            ("usage.import", self.color.usage_import),
        ] {
            for (background, fill) in [
                ("surface.chrome", self.color.surface_chrome),
                ("fill.selected", self.color.fill_selected),
                ("fill.selected-inactive", self.color.fill_selected_inactive),
                ("fill.hover", self.color.fill_hover),
                ("surface.overlay", self.color.surface_overlay),
            ] {
                add(name, ink, background, fill, 3.);
            }
        }
        for (name, ink) in [
            ("text.primary", self.color.text_primary),
            ("text.secondary", self.color.text_secondary),
            ("text.muted", self.color.text_muted),
            ("picker.match", self.color.picker_match),
        ] {
            add(
                name,
                ink,
                "surface.overlay",
                self.color.surface_overlay,
                4.5,
            );
        }
        for (background, fill) in [
            ("fill.active", self.color.fill_active),
            ("fill.selected", self.color.fill_selected),
        ] {
            add("accent.fg", self.color.accent_fg, background, fill, 3.);
        }
        for (name, ink) in [
            ("breakpoint.enabled", self.color.breakpoint_enabled),
            ("breakpoint.unverified", self.color.breakpoint_unverified),
            ("breakpoint.disabled", self.color.breakpoint_disabled),
        ] {
            for background in ["surface.editor", "editor.current-line"] {
                add(name, ink, background, color(background), 3.);
            }
        }
        let band = "editor.paused-line";
        let band_color = self.color.editor_paused_line;
        let arrow = self.color.breakpoint_paused_arrow;
        for (disc, ink) in [
            ("breakpoint.enabled", self.color.breakpoint_enabled),
            ("breakpoint.unverified", self.color.breakpoint_unverified),
            ("breakpoint.disabled", self.color.breakpoint_disabled),
        ] {
            add("breakpoint.paused-arrow", arrow, disc, ink, 3.);
            add(disc, ink, band, band_color, 3.);
        }
        add(
            "text.primary",
            self.color.text_primary,
            band,
            band_color,
            4.5,
        );
        for (name, ink) in self.syntax.entries() {
            add(name, ink, band, band_color, 4.5);
        }
        for (name, ink) in [
            ("editor.caret", self.color.editor_caret),
            ("editor.caret-secondary", self.color.editor_caret_secondary),
            ("editor.fold-chevron", self.color.editor_fold_chevron),
            (
                "editor.fold-chevron-hover",
                self.color.editor_fold_chevron_hover,
            ),
            ("diag.error", self.color.diag_error),
            ("diag.warning", self.color.diag_warning),
            ("diag.info", self.color.diag_info),
            ("diag.hint", self.color.diag_hint),
        ] {
            add(name, ink, band, band_color, 3.);
        }
        for (background, minimum) in [
            ("surface.editor", 1.10),
            ("editor.current-line", 1.05),
            ("editor.selection", 1.05),
            ("editor.selection-inactive", 1.05),
            ("editor.selection-secondary", 1.025),
            ("editor.selection-secondary-inactive", 1.025),
        ] {
            add(band, band_color, background, color(background), minimum);
        }
        for (name, ink) in [
            ("debug.variable-name", self.color.debug_variable_name),
            ("debug.variable-value", self.color.debug_variable_value),
            ("debug.variable-type", self.color.debug_variable_type),
        ] {
            for background in ["surface.chrome", "fill.hover", "fill.selected"] {
                add(name, ink, background, color(background), 4.5);
            }
        }
        for (name, ink) in [
            ("debug.variable-name", self.color.debug_variable_name),
            ("debug.variable-value", self.color.debug_variable_value),
            ("debug.variable-type", self.color.debug_variable_type),
        ] {
            add(name, ink, "surface.raised", self.color.surface_raised, 4.5);
        }
        for (name, ink) in [
            ("test.passed", self.color.test_passed),
            ("test.failed", self.color.test_failed),
            ("test.skipped", self.color.test_skipped),
            ("test.running", self.color.test_running),
            ("test.idle", self.color.test_idle),
        ] {
            for (background, fill) in [
                ("surface.editor", self.color.surface_editor),
                ("editor.current-line", self.color.editor_current_line),
                ("editor.paused-line", self.color.editor_paused_line),
            ] {
                add(name, ink, background, fill, 3.);
            }
        }
        for (background, fill) in [
            ("surface.editor", self.color.surface_editor),
            ("fill.hover", self.color.fill_hover),
            ("fill.selected", self.color.fill_selected),
        ] {
            add(
                "test.duration",
                self.color.test_duration,
                background,
                fill,
                4.5,
            );
            for (name, ink) in [
                ("test.passed", self.color.test_passed),
                ("test.failed", self.color.test_failed),
                ("test.skipped", self.color.test_skipped),
                ("test.running", self.color.test_running),
                ("test.idle", self.color.test_idle),
            ] {
                if background != "surface.editor" {
                    add(name, ink, background, fill, 3.);
                }
            }
        }
        for (name, ink) in [
            ("debug.console-input", self.color.debug_console_input),
            ("debug.console-stderr", self.color.debug_console_stderr),
            ("debug.console-error", self.color.debug_console_error),
            ("debug.variable-name", self.color.debug_variable_name),
            ("debug.variable-value", self.color.debug_variable_value),
            ("debug.variable-type", self.color.debug_variable_type),
        ] {
            add(name, ink, "surface.editor", self.color.surface_editor, 4.5);
        }
        for (name, ink) in [
            ("text.primary", self.color.text_primary),
            ("text.secondary", self.color.text_secondary),
            ("editor.line-number", self.color.editor_line_number),
        ] {
            add(
                name,
                ink,
                "editor.sticky-background",
                self.color.editor_sticky_background,
                4.5,
            );
        }
        for (name, ink) in [
            ("text.primary", self.color.text_primary),
            ("text.secondary", self.color.text_secondary),
        ] {
            add(
                name,
                ink,
                "editor.sticky-hover",
                self.color.editor_sticky_hover,
                4.5,
            );
        }
        for (name, ink, minimum) in [
            ("git.graph.lane-1", self.color.git_graph_lane_1, 3.),
            ("git.graph.lane-2", self.color.git_graph_lane_2, 3.),
            ("git.graph.lane-3", self.color.git_graph_lane_3, 3.),
            ("git.graph.lane-4", self.color.git_graph_lane_4, 3.),
            ("git.graph.lane-5", self.color.git_graph_lane_5, 3.),
            ("git.graph.lane-6", self.color.git_graph_lane_6, 3.),
            ("git.ref.head", self.color.git_ref_head, 4.5),
            ("git.ref.branch", self.color.git_ref_branch, 4.5),
            ("git.ref.remote", self.color.git_ref_remote, 4.5),
            ("git.ref.tag", self.color.git_ref_tag, 4.5),
        ] {
            for background in [
                "surface.chrome",
                "surface.editor",
                "surface.raised",
                "fill.hover",
                "fill.selected",
                "fill.selected-inactive",
            ] {
                add(name, ink, background, color(background), minimum);
            }
        }
        for (name, ink) in [
            ("annotate.age-1", self.color.annotate_age_1),
            ("annotate.age-2", self.color.annotate_age_2),
            ("annotate.age-3", self.color.annotate_age_3),
            ("annotate.age-4", self.color.annotate_age_4),
            ("annotate.age-5", self.color.annotate_age_5),
        ] {
            for (background, fill) in [
                ("surface.editor", self.color.surface_editor),
                ("editor.current-line", self.color.editor_current_line),
                ("editor.paused-line", self.color.editor_paused_line),
            ] {
                add(name, ink, background, fill, 4.5);
            }
        }
        for (name, ink) in [
            ("debug.inline-value", self.color.debug_inline_value),
            (
                "debug.inline-value-changed",
                self.color.debug_inline_value_changed,
            ),
        ] {
            for (background, fill) in [
                ("surface.editor", self.color.surface_editor),
                ("editor.current-line", self.color.editor_current_line),
                ("editor.paused-line", self.color.editor_paused_line),
            ] {
                add(name, ink, background, fill, 4.5);
            }
        }
        for (name, tint) in [
            ("annotate.tint-1", self.color.annotate_tint_1),
            ("annotate.tint-2", self.color.annotate_tint_2),
            ("annotate.tint-3", self.color.annotate_tint_3),
            ("annotate.tint-4", self.color.annotate_tint_4),
            ("annotate.tint-5", self.color.annotate_tint_5),
        ] {
            add("text.secondary", self.color.text_secondary, name, tint, 4.5);
        }
        for background in ["surface.editor", "fill.hover", "fill.selected"] {
            add(
                "todo.marker",
                self.color.todo_marker,
                background,
                color(background),
                4.5,
            );
        }
        pairs
    }
}
