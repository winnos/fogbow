use std::collections::VecDeque;

use tempest_dap::protocol::{EvaluateResult, Variable};

use super::{
    debug::{DebugCommand, DebugController, EvaluatePurpose, FrameSelection, Ticket, VariableRow},
    virtual_tree::{Key, Node, VirtualTree},
};

const HISTORY_LIMIT: usize = 50;

#[derive(Default)]
pub(crate) struct History {
    entries: VecDeque<String>,
    cursor: Option<usize>,
    draft: String,
}

impl History {
    pub(crate) fn push(&mut self, expression: String) {
        self.entries.retain(|entry| entry != &expression);
        self.entries.push_front(expression);
        self.entries.truncate(HISTORY_LIMIT);
        self.reset_navigation();
    }

    pub(crate) fn older(&mut self, current: String) -> Option<&str> {
        let next = self.cursor.map_or(0, |cursor| cursor + 1);
        let expression = self.entries.get(next)?;
        if self.cursor.is_none() {
            self.draft = current;
        }
        self.cursor = Some(next);
        Some(expression)
    }

    pub(crate) fn newer(&mut self) -> Option<&str> {
        self.cursor = self.cursor?.checked_sub(1);
        Some(match self.cursor {
            Some(cursor) => &self.entries[cursor],
            None => &self.draft,
        })
    }

    pub(crate) fn reset_navigation(&mut self) {
        self.cursor = None;
        self.draft.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Evaluation {
    pub ticket: Ticket,
    pub frame: FrameSelection,
    pub purpose: EvaluatePurpose,
}

impl Evaluation {
    pub(crate) fn is_current(self, controller: &DebugController) -> bool {
        controller.accepts_frame(self.ticket, self.frame)
    }
}

pub(crate) struct ValueResult {
    pub evaluation: Evaluation,
    pub pending: bool,
    pub tree: VirtualTree<VariableRow>,
    pub error: Option<String>,
    expression: String,
}

impl ValueResult {
    pub(crate) fn new(evaluation: Evaluation, expression: String) -> Self {
        Self {
            evaluation,
            pending: true,
            tree: VirtualTree::default(),
            error: None,
            expression,
        }
    }

    pub(crate) fn complete(&mut self, result: Result<EvaluateResult, String>) {
        self.pending = false;
        match result {
            Ok(value) => self.tree.set_roots(vec![node(VariableRow {
                name: self.expression.clone(),
                value: value.result,
                type_name: value.type_name,
                reference: value.variables_reference,
            })]),
            Err(message) => self.error = Some(message),
        }
    }

    pub(crate) fn toggle(&mut self, key: &Key) -> Option<DebugCommand> {
        let reference = self.tree.get(key)?.reference;
        let key = self.tree.toggle(key)?;
        let Evaluation {
            ticket,
            frame,
            purpose,
        } = self.evaluation;
        Some(DebugCommand::EvaluateChildren {
            ticket,
            frame,
            purpose,
            key,
            reference,
        })
    }

    pub(crate) fn children(&mut self, key: &Key, result: Result<Vec<Variable>, String>) {
        match result {
            Ok(children) => self.tree.set_children(
                key,
                children
                    .into_iter()
                    .map(|child| {
                        node(VariableRow {
                            name: child.name,
                            value: child.value,
                            type_name: child.type_name,
                            reference: child.variables_reference,
                        })
                    })
                    .collect(),
            ),
            Err(message) => {
                self.tree.load_failed(key);
                self.error = Some(message);
            }
        }
    }
}

fn node(row: VariableRow) -> Node<VariableRow> {
    Node {
        part: row.name.clone(),
        expandable: row.reference > 0,
        value: row,
        children: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_newest_first_deduplicated_and_capped_at_fifty() {
        let mut history = History::default();
        for n in 0..51 {
            history.push(n.to_string());
        }
        history.push("25".into());
        assert_eq!(history.entries.len(), 50);
        assert_eq!(history.entries[0], "25");
        assert_eq!(history.entries[1], "50");
        assert_eq!(history.entries.back().unwrap(), "1");
        assert_eq!(
            history
                .entries
                .iter()
                .filter(|entry| *entry == "25")
                .count(),
            1
        );
    }

    #[test]
    fn older_and_newer_cycle_history_and_restore_the_draft() {
        let mut history = History::default();
        assert_eq!(history.older("draft".into()), None);
        history.push("a".into());
        history.push("b".into());
        assert_eq!(history.older("draft".into()), Some("b"));
        assert_eq!(history.older("b".into()), Some("a"));
        assert_eq!(history.older("a".into()), None);
        assert_eq!(history.newer(), Some("b"));
        assert_eq!(history.newer(), Some("draft"));
        assert_eq!(history.newer(), None);
    }

    #[test]
    fn repeating_the_oldest_entry_at_the_cap_moves_it_first_and_drops_nothing() {
        let mut history = History::default();
        for n in 0..HISTORY_LIMIT {
            history.push(n.to_string());
        }
        assert_eq!(history.entries.len(), HISTORY_LIMIT);
        history.push("0".into());
        assert_eq!(history.entries.len(), HISTORY_LIMIT);
        assert_eq!(history.entries[0], "0");
        assert_eq!(history.entries.back().unwrap(), "1");
        history.push("new".into());
        assert_eq!(history.entries.len(), HISTORY_LIMIT);
        assert!(!history.entries.contains(&"1".to_owned()));
    }

    #[test]
    fn a_push_while_browsing_restarts_navigation_from_the_newest_entry() {
        let mut history = History::default();
        history.push("a".into());
        history.push("b".into());
        assert_eq!(history.older("draft".into()), Some("b"));
        assert_eq!(history.older("b".into()), Some("a"));
        history.push("a".into());
        assert_eq!(history.newer(), None);
        assert_eq!(history.older("next".into()), Some("a"));
        assert_eq!(history.older("a".into()), Some("b"));
        assert_eq!(history.newer(), Some("a"));
        assert_eq!(history.newer(), Some("next"));
    }
}
