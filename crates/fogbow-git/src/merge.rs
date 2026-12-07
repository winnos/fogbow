use std::time::Duration;

use crate::{Cancel, Repository, SequenceOutcome};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeMode {
    Default,
    FastForwardOnly,
    NoFastForward,
    Squash,
}

impl Repository {
    pub fn merge(&self, rev: &str, mode: MergeMode, timeout: Option<Duration>) -> SequenceOutcome {
        self.merge_with_args(rev, mode, timeout, &[], &Cancel::default())
    }

    pub(crate) fn merge_upstream(
        &self,
        rev: &str,
        message: &str,
        cancel: &Cancel,
    ) -> SequenceOutcome {
        self.merge_with_args(
            rev,
            MergeMode::Default,
            None,
            &["--no-overwrite-ignore", "-m", message],
            cancel,
        )
    }

    fn merge_with_args(
        &self,
        rev: &str,
        mode: MergeMode,
        timeout: Option<Duration>,
        extra: &[&str],
        cancel: &Cancel,
    ) -> SequenceOutcome {
        if let Err(error) = self
            .require_no_sequence_cancellable(cancel)
            .and_then(|()| self.require_clean_cancellable(true, cancel))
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
        self.run_sequence_cancellable(&args, timeout, &[], cancel)
    }
}
