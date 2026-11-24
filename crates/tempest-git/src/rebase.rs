use std::time::Duration;

use crate::{Repository, SequenceOutcome};

impl Repository {
    pub fn rebase(
        &self,
        upstream: &str,
        onto: Option<&str>,
        timeout: Option<Duration>,
    ) -> SequenceOutcome {
        if let Err(error) = self
            .require_no_sequence()
            .and_then(|()| self.require_clean(false))
        {
            return SequenceOutcome::Failed(error);
        }
        let mut args = vec!["rebase"];
        if let Some(base) = onto {
            args.extend(["--onto", base]);
        }
        args.extend(["--", upstream]);
        self.run_sequence(&args, timeout, &[])
    }
}
