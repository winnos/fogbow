use std::time::Duration;

use super::settings::Settings;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    OptimizeImports,
    EslintFix,
    Reformat,
    Cleanup,
}

impl Step {
    pub(crate) fn plan(settings: &Settings) -> Vec<Self> {
        let mut steps = Vec::new();
        if settings.actions_on_save_optimize_imports {
            steps.push(Self::OptimizeImports);
        }
        if settings.actions_on_save_eslint_fix {
            steps.push(Self::EslintFix);
        }
        if settings.actions_on_save_reformat {
            steps.push(Self::Reformat);
        }
        if !steps.is_empty() {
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
    Stopped,
}

// The status surface reads these fields when it shows the completed run.
#[allow(dead_code)]
#[derive(Debug)]
pub(crate) struct StepReport {
    pub(crate) step: Step,
    pub(crate) outcome: Outcome,
    pub(crate) duration: Duration,
}

pub(crate) enum State<R> {
    Running {
        step: Step,
        run: R,
    },
    Done {
        #[allow(dead_code)]
        reports: Vec<StepReport>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plan_filters_disabled_steps_and_puts_cleanup_last() {
        assert!(Step::plan(&Settings::default()).is_empty());
        for bits in 0..8 {
            let settings = Settings {
                actions_on_save_optimize_imports: bits & 1 != 0,
                actions_on_save_eslint_fix: bits & 2 != 0,
                actions_on_save_reformat: bits & 4 != 0,
                ..Settings::default()
            };
            let expected = [
                vec![],
                vec![Step::OptimizeImports, Step::Cleanup],
                vec![Step::EslintFix, Step::Cleanup],
                vec![Step::OptimizeImports, Step::EslintFix, Step::Cleanup],
                vec![Step::Reformat, Step::Cleanup],
                vec![Step::OptimizeImports, Step::Reformat, Step::Cleanup],
                vec![Step::EslintFix, Step::Reformat, Step::Cleanup],
                vec![
                    Step::OptimizeImports,
                    Step::EslintFix,
                    Step::Reformat,
                    Step::Cleanup,
                ],
            ];
            assert_eq!(Step::plan(&settings), expected[bits]);
        }
    }
}
