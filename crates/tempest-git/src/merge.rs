use std::time::Duration;

use crate::{Repository, SequenceOutcome};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeMode {
    Default,
    FastForwardOnly,
    NoFastForward,
    Squash,
}

impl Repository {
    pub fn merge(&self, rev: &str, mode: MergeMode, timeout: Option<Duration>) -> SequenceOutcome {
        if let Err(error) = self
            .require_no_sequence()
            .and_then(|()| self.require_clean(true))
        {
            return SequenceOutcome::Failed(error);
        }
        let flag = match mode {
            MergeMode::Default => "--ff",
            MergeMode::FastForwardOnly => "--ff-only",
            MergeMode::NoFastForward => "--no-ff",
            MergeMode::Squash => "--squash",
        };
        self.run_sequence(&["merge", "--no-edit", flag, "--", rev], timeout, &[])
    }
}
