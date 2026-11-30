//! TypeScript server memory settings and display.

pub const DEFAULT_MB: u32 = 4096;
pub const LADDER: [u32; 6] = [3072, 4096, 6144, 8192, 12288, 16384];

pub fn env_override(value: Option<&str>) -> Option<u32> {
    value
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|&value| value > 0)
}

pub fn start_limit(override_mb: Option<u32>, setting_mb: u32) -> u32 {
    override_mb.unwrap_or(setting_mb)
}

pub fn next_limit(current_mb: u32, physical_mb: u64) -> Option<u32> {
    let current = if current_mb == 0 {
        DEFAULT_MB
    } else {
        current_mb
    };
    LADDER
        .into_iter()
        .find(|&mb| mb > current && u64::from(mb) <= physical_mb / 2)
}

pub(crate) fn physical_memory_mb() -> u64 {
    use std::{process::Command, sync::OnceLock};

    static PHYSICAL_MB: OnceLock<u64> = OnceLock::new();
    *PHYSICAL_MB.get_or_init(|| {
        Command::new("/usr/sbin/sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| {
                std::str::from_utf8(&output.stdout)
                    .ok()?
                    .trim()
                    .parse::<u64>()
                    .ok()
            })
            .map_or(0, |bytes| bytes / MB)
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Readout {
    pub text: String,
    pub tooltip: String,
    pub warning: bool,
}

const MB: u64 = 1024 * 1024;
const GB: u64 = 1024 * MB;

fn size(bytes: u64) -> String {
    if bytes < GB {
        format!("{} MB", ((bytes + 5 * MB) / (10 * MB)) * 10)
    } else {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    }
}

pub fn readout(sample: &tempest_lsp::memory::Sample, limit_mb: u32) -> Readout {
    let total = sample.total();
    let wrapper = sample
        .members
        .iter()
        .find(|member| member.pid == sample.leader)
        .map_or(0, |member| member.resident_bytes);
    let limit = if limit_mb == 0 {
        "automatic".into()
    } else {
        format!("{limit_mb} MB")
    };
    Readout {
        text: size(total),
        tooltip: format!(
            "TypeScript {} · wrapper {} · limit {limit}",
            size(total - wrapper),
            size(wrapper),
        ),
        warning: limit_mb != 0 && total >= (u64::from(limit_mb) * MB * 85).div_ceil(100),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_lsp::memory::{Member, Sample};

    #[test]
    fn a_valid_override_wins_over_the_setting_and_zero_means_auto() {
        assert_eq!(DEFAULT_MB, 4096);
        assert_eq!(env_override(Some("768")), Some(768));
        assert_eq!(start_limit(env_override(Some("768")), 6144), 768);
        assert_eq!(start_limit(env_override(Some("768")), 0), 768);
        for override_value in [
            None,
            Some(""),
            Some("0"),
            Some("-1"),
            Some("1.5"),
            Some("4294967296"),
        ] {
            assert_eq!(env_override(override_value), None);
            assert_eq!(start_limit(env_override(override_value), 6144), 6144);
            assert_eq!(start_limit(env_override(override_value), 0), 0);
        }
    }

    fn sample(child_mb: u64, wrapper_mb: u64) -> Sample {
        Sample {
            leader: 1,
            members: vec![
                Member {
                    pid: 1,
                    resident_bytes: wrapper_mb * 1024 * 1024,
                    footprint_bytes: 100 * 1024 * 1024,
                },
                Member {
                    pid: 2,
                    resident_bytes: child_mb * 1024 * 1024,
                    footprint_bytes: 4096 * 1024 * 1024,
                },
            ],
        }
    }

    #[test]
    fn sizes_round_for_display_and_warn_near_the_limit() {
        assert_eq!(readout(&sample(412, 0), 4096).text, "410 MB");
        assert_eq!(readout(&sample(416, 0), 4096).text, "420 MB");
        assert_eq!(readout(&sample(1023, 0), 4096).text, "1020 MB");
        assert_eq!(readout(&sample(1024, 0), 4096).text, "1.0 GB");
        assert!(!readout(&sample(3481, 0), 4096).warning);
        assert!(readout(&sample(3482, 0), 4096).warning);
        let warning = readout(&sample(3584, 64), 4096);
        assert_eq!(warning.text, "3.6 GB");
        assert!(warning.warning);
        assert!(!readout(&sample(3584, 64), 0).warning);
    }

    #[test]
    fn the_tooltip_breaks_down_server_and_wrapper() {
        let sample = sample(1239, 64);
        assert_eq!(
            readout(&sample, 4096).tooltip,
            "TypeScript 1.2 GB · wrapper 60 MB · limit 4096 MB"
        );
        assert_eq!(
            readout(&sample, 0).tooltip,
            "TypeScript 1.2 GB · wrapper 60 MB · limit automatic"
        );
    }

    #[test]
    fn a_few_megabytes_of_drift_do_not_change_the_readout() {
        assert_eq!(
            readout(&sample(352, 60), 4096),
            readout(&sample(353, 61), 4096)
        );
        assert_eq!(
            readout(&sample(3127, 60), 4096),
            readout(&sample(3130, 61), 4096)
        );
    }

    #[test]
    fn the_next_limit_is_the_first_rung_above_and_never_past_half_of_memory() {
        for (current, physical, next) in [
            (64, 8192, Some(3072)),
            (3072, 8192, Some(4096)),
            (4096, 12287, None),
            (4096, 12288, Some(6144)),
            (0, 12288, Some(6144)),
            (6144, 16384, Some(8192)),
            (8192, 24576, Some(12288)),
            (12288, 32768, Some(16384)),
            (16384, 65536, None),
            (4096, 0, None),
        ] {
            assert_eq!(next_limit(current, physical), next);
        }
    }
}
