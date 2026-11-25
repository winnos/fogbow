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
        self.merge_with_args(rev, mode, timeout, &[])
    }

    pub(crate) fn merge_upstream(&self, rev: &str, message: &str) -> SequenceOutcome {
        self.merge_with_args(
            rev,
            MergeMode::Default,
            None,
            &["--no-overwrite-ignore", "-m", message],
        )
    }

    fn merge_with_args(
        &self,
        rev: &str,
        mode: MergeMode,
        timeout: Option<Duration>,
        extra: &[&str],
    ) -> SequenceOutcome {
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
        let mut args = vec!["merge", "--no-edit", flag];
        args.extend(extra);
        args.extend(["--", rev]);
        self.run_sequence(&args, timeout, &[])
    }
}
