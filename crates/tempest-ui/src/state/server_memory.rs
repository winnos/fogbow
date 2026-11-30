//! TypeScript server memory settings.

pub const DEFAULT_MB: u32 = 4096;

pub fn env_override(value: Option<&str>) -> Option<u32> {
    value
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|&value| value > 0)
}

pub fn start_limit(override_mb: Option<u32>, setting_mb: u32) -> u32 {
    override_mb.unwrap_or(setting_mb)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
