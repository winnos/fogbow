use std::{
    collections::{BTreeMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    time::{Duration, Instant},
};

use tempest_dap::{SessionId, protocol::Variable};

use super::{debug::Ticket, label};

pub(crate) const MAX_SCOPES: usize = 4;
const MAX_VARIABLES: usize = 200;
const MAX_VALUE_CHARS: usize = 60;
const HISTORY_SIZE: usize = 8;
const STEP_HOLD: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopFrame {
    pub ticket: Ticket,
    pub thread: i64,
    pub id: i64,
    pub path: PathBuf,
    pub line: u32,
    pub column: u32,
}

type Bindings = BTreeMap<String, Binding>;

struct Binding {
    text: String,
    fingerprint: u64,
}

impl Binding {
    fn new(raw: &str) -> Self {
        let mut hash = DefaultHasher::new();
        raw.hash(&mut hash);
        let preview: String = raw
            .chars()
            .take(MAX_VALUE_CHARS)
            .map(|ch| match ch {
                '\u{2028}' | '\u{2029}' => '\u{fffd}',
                _ => ch,
            })
            .collect();
        Self {
            text: label::single_line(&preview),
            fingerprint: hash.finish(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct InlineValue {
    pub text: String,
    pub changed: bool,
}

#[derive(Debug)]
pub struct InlineSet {
    pub frame: TopFrame,
    pub values: BTreeMap<String, InlineValue>,
}

struct Collection {
    frame: TopFrame,
    progress: Progress,
}

enum Progress {
    Scopes,
    Variables(Vec<Option<BTreeMap<String, String>>>),
    Ready(Bindings),
}

#[derive(PartialEq, Eq)]
struct Function {
    session: SessionId,
    thread: i64,
    source: PathBuf,
    start_line: u32,
}

enum Hold {
    Pending,
    Until(Instant),
}

#[derive(Default)]
pub struct InlineValues {
    enabled: bool,
    shown: Option<InlineSet>,
    collecting: Option<Collection>,
    history: VecDeque<(Function, BTreeMap<String, u64>)>,
    hold: Option<Hold>,
}

impl InlineValues {
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.clear_session();
        }
    }

    pub fn shown(&self) -> Option<&InlineSet> {
        self.shown.as_ref()
    }

    pub fn ready(&self) -> Option<&TopFrame> {
        let collection = self.collecting.as_ref()?;
        matches!(collection.progress, Progress::Ready(_)).then_some(&collection.frame)
    }

    pub(crate) fn begin(&mut self, frame: TopFrame) -> bool {
        if !self.enabled
            || self.collecting.is_some()
            || self
                .shown
                .as_ref()
                .is_some_and(|set| set.frame.ticket == frame.ticket)
        {
            return false;
        }
        self.collecting = Some(Collection {
            frame,
            progress: Progress::Scopes,
        });
        true
    }

    pub(crate) fn frame(&self) -> Option<&TopFrame> {
        Some(&self.collecting.as_ref()?.frame)
    }

    pub(crate) fn expect_scopes(&mut self, count: usize) {
        let Some(collection) = self
            .collecting
            .as_mut()
            .filter(|set| matches!(set.progress, Progress::Scopes))
        else {
            return;
        };
        collection.progress = if count == 0 {
            Progress::Ready(BTreeMap::new())
        } else {
            Progress::Variables((0..count).map(|_| None).collect())
        };
    }

    pub(crate) fn waiting_for_scopes(&self) -> bool {
        self.collecting
            .as_ref()
            .is_some_and(|set| matches!(set.progress, Progress::Scopes))
    }

    pub(crate) fn variables(&mut self, scope: usize, variables: Vec<Variable>) {
        let Some(collection) = self.collecting.as_mut() else {
            return;
        };
        let Progress::Variables(scopes) = &mut collection.progress else {
            return;
        };
        let Some(slot) = scopes.get_mut(scope).filter(|slot| slot.is_none()) else {
            return;
        };
        let mut bindings = BTreeMap::new();
        for variable in variables.into_iter().take(MAX_VARIABLES) {
            bindings.entry(variable.name).or_insert(variable.value);
        }
        *slot = Some(bindings);
        if scopes.iter().all(Option::is_some) {
            let mut bindings = BTreeMap::new();
            for (name, value) in std::mem::take(scopes).into_iter().flatten().flatten() {
                bindings
                    .entry(name)
                    .and_modify(|previous: &mut Option<String>| {
                        if previous.as_ref().is_some_and(|previous| *previous != value) {
                            *previous = None;
                        }
                    })
                    .or_insert(Some(value));
            }
            collection.progress = Progress::Ready(
                bindings
                    .into_iter()
                    .filter_map(|(name, value)| Some((name, Binding::new(&value?))))
                    .collect(),
            );
        }
    }

    /// The document supplies the canonical path and the syntax lookup supplies the function row.
    pub fn publish(&mut self, source: PathBuf, start_line: u32) {
        let Some(Collection {
            frame,
            progress: Progress::Ready(bindings),
        }) = self
            .collecting
            .take_if(|set| matches!(set.progress, Progress::Ready(_)))
        else {
            return;
        };
        let function = Function {
            session: frame.ticket.session,
            thread: frame.thread,
            source,
            start_line,
        };
        let previous = self
            .history
            .iter()
            .position(|(key, _)| *key == function)
            .and_then(|index| self.history.remove(index))
            .map(|(_, bindings)| bindings);
        let mut fingerprints = BTreeMap::new();
        let values = bindings
            .into_iter()
            .map(|(name, binding)| {
                let changed = previous
                    .as_ref()
                    .and_then(|values| values.get(&name))
                    .is_some_and(|previous| *previous != binding.fingerprint);
                fingerprints.insert(name.clone(), binding.fingerprint);
                (
                    name,
                    InlineValue {
                        text: binding.text,
                        changed,
                    },
                )
            })
            .collect();
        self.history.push_back((function, fingerprints));
        if self.history.len() > HISTORY_SIZE {
            self.history.pop_front();
        }
        self.shown = Some(InlineSet { frame, values });
        self.hold = None;
    }

    pub(crate) fn prepare_step(&mut self, ticket: Ticket, thread: i64) {
        if self.hold.is_none()
            && self
                .shown
                .as_ref()
                .is_some_and(|set| set.frame.ticket == ticket && set.frame.thread == thread)
        {
            self.hold = Some(Hold::Pending);
        }
    }

    pub(crate) fn arm_hold(&mut self, now: Instant) -> Option<Instant> {
        if matches!(self.hold, Some(Hold::Pending)) {
            let until = now + STEP_HOLD;
            self.hold = Some(Hold::Until(until));
            return Some(until);
        }
        None
    }

    pub(crate) fn expire(&mut self, now: Instant) -> bool {
        if matches!(self.hold, Some(Hold::Until(until)) if now >= until) {
            self.hold = None;
            self.shown = None;
            return true;
        }
        false
    }

    pub(crate) fn continued(&mut self, session: SessionId, thread: i64, all: bool) {
        let matches =
            |frame: &TopFrame| frame.ticket.session == session && (all || frame.thread == thread);
        if self.frame().is_some_and(matches) {
            self.collecting = None;
        }
        if self.hold.is_none() && self.shown.as_ref().is_some_and(|set| matches(&set.frame)) {
            self.shown = None;
        }
    }

    pub(crate) fn stopped(&mut self, session: SessionId) {
        self.collecting = None;
        if self.hold.is_none()
            || self
                .shown
                .as_ref()
                .is_some_and(|set| set.frame.ticket.session != session)
        {
            self.clear();
        }
    }

    pub(crate) fn select_session(&mut self, session: SessionId) {
        if self
            .frame()
            .is_some_and(|frame| frame.ticket.session != session)
        {
            self.collecting = None;
        }
        if self
            .shown
            .as_ref()
            .is_some_and(|set| set.frame.ticket.session != session)
        {
            self.shown = None;
            self.hold = None;
        }
    }

    pub(crate) fn clear(&mut self) {
        self.shown = None;
        self.collecting = None;
        self.hold = None;
    }

    pub(crate) fn clear_session(&mut self) {
        self.clear();
        self.history.clear();
    }

    pub(crate) fn child_ended(&mut self, session: SessionId) {
        if self
            .frame()
            .is_some_and(|frame| frame.ticket.session == session)
        {
            self.collecting = None;
        }
        if self
            .shown
            .as_ref()
            .is_some_and(|set| set.frame.ticket.session == session)
        {
            self.shown = None;
            self.hold = None;
        }
        self.history.retain(|(key, _)| key.session != session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(generation: u64) -> TopFrame {
        TopFrame {
            ticket: Ticket {
                launch: 1,
                session: SessionId::ROOT,
                generation,
            },
            thread: 7,
            id: 13,
            path: "/project/app.js".into(),
            line: 5,
            column: 1,
        }
    }

    fn variable(value: &str) -> Variable {
        Variable {
            name: "count".into(),
            value: value.into(),
            type_name: None,
            variables_reference: 0,
        }
    }

    fn enabled() -> InlineValues {
        let mut values = InlineValues::default();
        values.set_enabled(true);
        values
    }

    fn publish(values: &mut InlineValues, generation: u64, row: u32, text: &str) {
        values.stopped(SessionId::ROOT);
        assert!(values.begin(frame(generation)));
        values.expect_scopes(1);
        values.variables(0, vec![variable(text)]);
        values.publish(frame(generation).path, row);
    }

    fn shown(values: &InlineValues) -> &InlineValue {
        &values.shown().unwrap().values["count"]
    }

    fn held(now: Instant) -> InlineValues {
        let mut values = enabled();
        publish(&mut values, 1, 0, "1");
        values.prepare_step(frame(1).ticket, 7);
        assert_eq!(values.arm_hold(now), Some(now + Duration::from_millis(250)));
        values
    }

    #[test]
    fn a_completed_set_replaces_the_shown_set_atomically() {
        let mut values = held(Instant::now());
        values.stopped(SessionId::ROOT);
        assert!(values.begin(frame(2)));
        values.expect_scopes(2);
        values.variables(0, vec![variable("2")]);
        values.publish(frame(2).path, 0);
        assert_eq!(shown(&values).text, "1");
        values.variables(1, Vec::new());
        values.publish(frame(2).path, 0);
        assert_eq!(shown(&values).text, "2");
    }

    #[test]
    fn a_changed_value_is_flagged_against_the_previous_stop() {
        let mut values = enabled();
        for (generation, text, changed) in [(1, "1", false), (2, "2", true), (3, "2", false)] {
            publish(&mut values, generation, 0, text);
            assert_eq!(shown(&values).changed, changed);
        }
    }

    #[test]
    fn stepping_into_a_callee_and_back_still_flags_the_callers_change() {
        let mut values = enabled();
        publish(&mut values, 1, 0, "1");
        publish(&mut values, 2, 10, "2");
        assert!(!shown(&values).changed);
        publish(&mut values, 3, 0, "2");
        assert!(shown(&values).changed);
    }

    #[test]
    fn the_ninth_function_evicts_the_oldest_history() {
        let mut values = enabled();
        for row in 0..8 {
            publish(&mut values, u64::from(row) + 1, row, "1");
        }
        publish(&mut values, 9, 0, "1");
        publish(&mut values, 10, 8, "1");
        publish(&mut values, 11, 1, "2");
        assert!(!shown(&values).changed);
        publish(&mut values, 12, 0, "2");
        assert!(shown(&values).changed);
    }

    #[test]
    fn a_step_keeps_the_previous_set_until_the_new_one_completes() {
        let now = Instant::now();
        let mut values = held(now);
        values.stopped(SessionId::ROOT);
        assert_eq!(shown(&values).text, "1");
        publish(&mut values, 2, 0, "2");
        assert!(!values.expire(now + Duration::from_millis(250)));
        assert_eq!(shown(&values).text, "2");
    }

    #[test]
    fn the_hold_expires_at_250_ms_and_not_before() {
        let now = Instant::now();
        let mut values = held(now);
        assert!(!values.expire(now + Duration::from_millis(249)));
        assert_eq!(shown(&values).text, "1");
        assert!(values.expire(now + Duration::from_millis(250)));
        assert!(values.shown().is_none());
    }

    #[test]
    fn continue_clears_immediately() {
        let mut values = enabled();
        publish(&mut values, 1, 0, "1");
        values.continued(SessionId::ROOT, 7, false);
        assert!(values.shown().is_none());
    }

    #[test]
    fn a_continued_event_does_not_clear_a_held_set() {
        let mut values = held(Instant::now());
        values.continued(SessionId::ROOT, 7, true);
        assert_eq!(shown(&values).text, "1");
        assert!(!shown(&values).changed);
    }

    #[test]
    fn a_stop_in_another_session_clears() {
        let mut values = held(Instant::now());
        values.stopped(SessionId(1));
        assert!(values.shown().is_none());
    }

    #[test]
    fn values_are_single_line_and_cut_to_60_chars() {
        let mut values = enabled();
        publish(&mut values, 1, 0, &format!("a\n{}", "é".repeat(100)));
        assert_eq!(shown(&values).text, format!("a�{}", "é".repeat(58)));
    }

    #[test]
    fn changes_past_the_preview_limit_are_still_flagged() {
        let mut values = enabled();
        let prefix = "x".repeat(60);
        publish(&mut values, 1, 0, &format!("{prefix}1"));
        publish(&mut values, 2, 0, &format!("{prefix}2"));
        assert_eq!(shown(&values).text, prefix);
        assert!(shown(&values).changed);
    }

    #[test]
    fn different_values_in_two_scopes_hide_the_name() {
        let mut values = enabled();
        assert!(values.begin(frame(1)));
        values.expect_scopes(2);
        values.variables(1, vec![variable("outer")]);
        values.variables(0, vec![variable("inner")]);
        values.publish(frame(1).path, 0);
        assert!(!values.shown().unwrap().values.contains_key("count"));
    }
}
