use std::time::Duration;

use crate::{GitError, Repository, SequenceOutcome};

impl Repository {
    pub fn cherry_pick(
        &self,
        oids: &[&str],
        record_origin: bool,
        timeout: Option<Duration>,
    ) -> SequenceOutcome {
        if let Err(error) = self
            .require_no_sequence()
            .and_then(|()| self.require_clean(true))
        {
            return SequenceOutcome::Failed(error);
        }
        if oids.is_empty() {
            return SequenceOutcome::Failed(GitError::Failed {
                code: None,
                stderr: "Choose at least one commit to cherry-pick".into(),
            });
        }
        let mut args = vec!["cherry-pick"];
        if record_origin {
            args.push("-x");
        }
        args.push("--");
        args.extend_from_slice(oids);
        self.run_sequence(&args, timeout, &[])
    }
}
