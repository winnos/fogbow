//! Entry point for the opt-in framework workload.
use crate::foundation::Foundation;

impl Foundation {
    pub fn prepare_frameworks_perf(&mut self) {
        self.prepare_frameworks_scene_driver();
    }
}
