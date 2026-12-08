use fogbow_lsp::web::ServerKind;
use std::time::Duration;

use super::settings::Settings;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    OptimizeImports,
    EslintFix,
    StylelintFix,
    Reformat,
    Cleanup,
}

impl Step {
    pub(crate) fn plan(settings: &Settings, web: Option<ServerKind>) -> Vec<Self> {
        if web == Some(ServerKind::Python) {
            return if settings.actions_on_save_reformat_python {
                vec![Self::Reformat, Self::Cleanup]
            } else {
                Vec::new()
            };
        }
        let mut steps = Vec::new();
        if settings.actions_on_save_optimize_imports {
            steps.push(Self::OptimizeImports);
        }
        if settings.actions_on_save_eslint_fix {
            steps.push(Self::EslintFix);
        }
        if web == Some(ServerKind::Css) && settings.actions_on_save_stylelint_fix {
            steps.push(Self::StylelintFix);
        }
        let reformat = if web.is_some() {
            settings.actions_on_save_reformat_web
        } else {
            settings.actions_on_save_reformat
        };
        if reformat {
            steps.push(Self::Reformat);
        }
        if !steps.is_empty() || settings.actions_on_save_reformat {
            steps.push(Self::Cleanup);
        }
        steps
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Applied,
    Unchanged,
    Skipped(String),
    Failed(String),
    Stopped(StopReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StopReason {
    Cancelled,
    FileChanged,
    Interrupted(&'static str),
}

#[derive(Debug)]
pub(crate) struct StepReport {
    pub(crate) step: Step,
    pub(crate) outcome: Outcome,
    pub(crate) duration: Duration,
}

pub(crate) enum State<R> {
    Running { step: Step, run: R },
    Done { reports: Vec<StepReport> },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plan_filters_disabled_steps_and_puts_cleanup_last() {
        assert!(Step::plan(&Settings::default(), Some(ServerKind::Css)).is_empty());
        use Step::{Cleanup, EslintFix, OptimizeImports, Reformat, StylelintFix};
        let expected: [&[Step]; 16] = [
            &[],
            &[OptimizeImports, Cleanup],
            &[EslintFix, Cleanup],
            &[OptimizeImports, EslintFix, Cleanup],
            &[Reformat, Cleanup],
            &[OptimizeImports, Reformat, Cleanup],
            &[EslintFix, Reformat, Cleanup],
            &[OptimizeImports, EslintFix, Reformat, Cleanup],
            &[StylelintFix, Cleanup],
            &[OptimizeImports, StylelintFix, Cleanup],
            &[EslintFix, StylelintFix, Cleanup],
            &[OptimizeImports, EslintFix, StylelintFix, Cleanup],
            &[StylelintFix, Reformat, Cleanup],
            &[OptimizeImports, StylelintFix, Reformat, Cleanup],
            &[EslintFix, StylelintFix, Reformat, Cleanup],
            &[OptimizeImports, EslintFix, StylelintFix, Reformat, Cleanup],
        ];
        for (bits, steps) in expected.iter().enumerate() {
            let settings = Settings {
                actions_on_save_optimize_imports: bits & 1 != 0,
                actions_on_save_eslint_fix: bits & 2 != 0,
                actions_on_save_reformat: bits & 4 != 0,
                actions_on_save_reformat_web: bits & 4 != 0,
                actions_on_save_stylelint_fix: bits & 8 != 0,
                ..Settings::default()
            };
            assert_eq!(Step::plan(&settings, Some(ServerKind::Css)), *steps);
            assert_eq!(
                Step::plan(&settings, Some(ServerKind::Html)),
                expected[bits & 7]
            );
            assert_eq!(Step::plan(&settings, None), expected[bits & 7]);
        }
    }

    #[test]
    fn the_python_plan_never_contains_imports_or_eslint_steps() {
        let mut settings = Settings {
            actions_on_save_optimize_imports: true,
            actions_on_save_eslint_fix: true,
            actions_on_save_stylelint_fix: true,
            actions_on_save_reformat: true,
            actions_on_save_reformat_web: true,
            ..Settings::default()
        };
        assert!(Step::plan(&settings, Some(ServerKind::Python)).is_empty());
        settings.actions_on_save_reformat_python = true;
        assert_eq!(
            Step::plan(&settings, Some(ServerKind::Python)),
            [Step::Reformat, Step::Cleanup]
        );
    }

    #[test]
    fn a_css_document_still_uses_the_web_setting() {
        let mut settings = Settings {
            actions_on_save_reformat_python: true,
            ..Settings::default()
        };
        assert!(Step::plan(&settings, Some(ServerKind::Css)).is_empty());
        settings.actions_on_save_reformat_web = true;
        assert_eq!(
            Step::plan(&settings, Some(ServerKind::Css)),
            [Step::Reformat, Step::Cleanup]
        );
    }

    #[test]
    fn vue_svelte_and_rust_documents_reformat_under_the_web_setting_only() {
        let web_only = Settings {
            actions_on_save_reformat_web: true,
            ..Settings::default()
        };
        let general_only = Settings {
            actions_on_save_reformat: true,
            ..Settings::default()
        };
        for (path, expected) in [
            ("a.vue", ServerKind::Vue),
            ("a.svelte", ServerKind::Svelte),
            ("a.rs", ServerKind::Rust),
        ] {
            let kind =
                crate::state::web_lsp::primary(std::path::Path::new(path)).map(|(kind, _)| kind);
            assert_eq!(kind, Some(expected), "{path}");
            assert_eq!(
                Step::plan(&web_only, kind),
                [Step::Reformat, Step::Cleanup],
                "{path}"
            );
            assert_eq!(Step::plan(&general_only, kind), [Step::Cleanup], "{path}");
        }
    }
}
