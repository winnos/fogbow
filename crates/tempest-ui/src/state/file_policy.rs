//! One file policy and one immutable mode decision per successful open.
#[derive(Debug, Clone, Copy)]
pub struct FileThresholds {
    pub large_file_bytes: u64,
    pub max_file_bytes: u64,
    pub long_line_bytes: usize,
}
pub const FILE_THRESHOLDS: FileThresholds = FileThresholds {
    large_file_bytes: 20_000_000,
    max_file_bytes: 256_000_000,
    long_line_bytes: 10_000,
};
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FileMode {
    #[default]
    Normal,
    Large {
        size_bytes: u64,
    },
}
impl FileThresholds {
    pub fn mode(&self, size_bytes: u64) -> FileMode {
        if size_bytes > self.large_file_bytes {
            FileMode::Large { size_bytes }
        } else {
            FileMode::Normal
        }
    }
}
impl FileMode {
    pub fn language_features_enabled(self) -> bool {
        matches!(self, Self::Normal)
    }
    pub fn status_text(self) -> Option<String> {
        match self {
            Self::Normal => None,
            Self::Large { size_bytes } => Some(format!(
                "Large file ({} MB) · highlighting and language server off",
                size_bytes / 1_000_000
            )),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_file_mode_starts_above_the_threshold() {
        assert_eq!(FILE_THRESHOLDS.large_file_bytes, 20_000_000);
        assert_eq!(FILE_THRESHOLDS.max_file_bytes, 256_000_000);
        assert_eq!(FILE_THRESHOLDS.long_line_bytes, 10_000);
        assert_eq!(FILE_THRESHOLDS.mode(20_000_000), FileMode::Normal);
        assert_eq!(
            FILE_THRESHOLDS.mode(20_000_001),
            FileMode::Large {
                size_bytes: 20_000_001
            }
        );
    }
    #[test]
    fn status_text_for_large_file_mode() {
        assert_eq!(FileMode::Normal.status_text(), None);
        assert_eq!(
            FILE_THRESHOLDS.mode(27_337_716).status_text().as_deref(),
            Some("Large file (27 MB) · highlighting and language server off")
        );
    }
}
