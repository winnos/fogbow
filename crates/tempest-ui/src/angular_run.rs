//! Discovered Angular CLI choices in the existing Run selector.

use gpui::Context;
use tempest_run::{AngularTarget, RunConfiguration};

use crate::{foundation::Foundation, npm_scripts::TRUST_NOTICE, state::menu::Row};

impl Foundation {
    fn angular_run_choices(&self) -> impl Iterator<Item = RunConfiguration> + '_ {
        self.angular_targets
            .iter()
            .filter_map(AngularTarget::configuration)
            .filter(move |candidate| {
                !self
                    .run_configs
                    .saved
                    .iter()
                    .chain(&self.run_configs.temporary)
                    .any(|entry| entry.target == candidate.target)
            })
    }

    pub(crate) fn append_angular_run_rows(&self, rows: &mut Vec<Row>) {
        let first = rows.len();
        let untrusted = (self.server_trust() != Some(true)).then_some(TRUST_NOTICE);
        rows.extend(
            self.angular_run_choices()
                .enumerate()
                .map(|(index, entry)| {
                    let problem = self.configuration_problem(&entry);
                    let mut row = Row::configuration(entry.name, first + index, false, untrusted);
                    if untrusted.is_none()
                        && let Some(problem) = problem
                    {
                        // Selection exposes the normal Run configuration problem and still permits Save.
                        row.disabled_reason = Some(problem.message());
                        if problem == crate::state::run_configs::Invalid::AngularCli {
                            row.annotation = Some("CLI missing");
                        }
                    }
                    row
                }),
        );
    }

    pub(crate) fn angular_run_choice(&self, index: usize) -> Option<RunConfiguration> {
        self.angular_run_choices().nth(index)
    }

    pub(crate) fn angular_run_choice_count(&self) -> usize {
        self.angular_run_choices().count()
    }

    pub(crate) fn arrange_angular_run_scene(&mut self, cx: &mut Context<Self>) {
        if self.angular_targets.is_empty() || self.run_menu_target {
            return;
        }
        self.toggle_run_menu(cx);
        if self.run_menu_target
            && let Some(menu) = &mut self.menu
        {
            menu.animate = false;
            self.run_selector_scene = true;
            self.hold_scene_caret(cx);
        }
    }

    pub(crate) fn replace_angular_run_targets(
        &mut self,
        targets: Vec<AngularTarget>,
        cx: &mut Context<Self>,
    ) {
        if self.angular_targets == targets {
            return;
        }
        self.angular_targets = targets;
        // An open selector's row indices describe the earlier snapshot.
        if self.run_menu_target {
            self.clear_menu(cx);
        }
    }
}
