//! Terminal key sequences follow xterm's normal and application cursor modes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mods {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub command: bool,
}

pub fn encode(key: &str, mods: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    if mods.command {
        return match (key, mods.shift || mods.alt || mods.control) {
            ("left", false) => Some(vec![1]),
            ("right", false) => Some(vec![5]),
            ("backspace", false) => Some(vec![21]),
            _ => None,
        };
    }
    let modifier = 1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.control);
    let unmodified = modifier == 1;
    let arrow = |suffix| {
        if !unmodified {
            format!("\x1b[1;{modifier}{suffix}").into_bytes()
        } else if app_cursor {
            vec![0x1b, b'O', suffix as u8]
        } else {
            vec![0x1b, b'[', suffix as u8]
        }
    };
    let tilde = |number| {
        if unmodified {
            format!("\x1b[{number}~").into_bytes()
        } else {
            format!("\x1b[{number};{modifier}~").into_bytes()
        }
    };
    let bytes = match key {
        "enter" => vec![b'\r'],
        "backspace" if mods.alt => b"\x1b\x7f".to_vec(),
        "backspace" => vec![0x7f],
        "tab" if mods.shift && !mods.control => b"\x1b[Z".to_vec(),
        "tab" => vec![b'\t'],
        "escape" if !mods.alt => vec![0x1b],
        "left" if modifier == 3 => b"\x1bb".to_vec(),
        "right" if modifier == 3 => b"\x1bf".to_vec(),
        "left" => arrow('D'),
        "right" => arrow('C'),
        "up" => arrow('A'),
        "down" => arrow('B'),
        "home" => arrow('H'),
        "end" => arrow('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        _ if function_number(key).is_some() => {
            let number = function_number(key)?;
            if number <= 4 {
                let suffix = b'P' + number - 1;
                if unmodified {
                    vec![0x1b, b'O', suffix]
                } else {
                    format!("\x1b[1;{modifier}{}", char::from(suffix)).into_bytes()
                }
            } else {
                tilde([15, 17, 18, 19, 20, 21, 23, 24][(number - 5) as usize])
            }
        }
        _ if mods.control => {
            let control = match key {
                "space" | "@" | "2" => 0,
                "`" => 0,
                "3" => 0x1b,
                "4" => 0x1c,
                "5" => 0x1d,
                "6" => 0x1e,
                "7" => 0x1f,
                "?" | "8" => 0x7f,
                _ => match key.as_bytes() {
                    [digit @ (b'0' | b'1' | b'9')] => *digit,
                    [byte @ (b'a'..=b'z' | b'A'..=b'Z' | b'['..=b'_' | b'{'..=b'}')] => byte & 0x1f,
                    _ => return None,
                },
            };
            if mods.alt {
                vec![0x1b, control]
            } else {
                vec![control]
            }
        }
        _ => return None,
    };
    Some(bytes)
}

fn function_number(key: &str) -> Option<u8> {
    key.strip_prefix('f')?
        .parse::<u8>()
        .ok()
        .filter(|number| (1..=12).contains(number))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{
        actions::{ALT, CTRL, SHIFT},
        keymap::Keymap,
    };

    #[test]
    fn arrows_follow_application_cursor_mode() {
        assert_eq!(encode("up", Mods::default(), false).unwrap(), b"\x1b[A");
        assert_eq!(encode("up", Mods::default(), true).unwrap(), b"\x1bOA");
    }

    #[test]
    fn option_backspace_sends_escape_delete() {
        let mods = Mods {
            alt: true,
            ..Mods::default()
        };
        assert_eq!(
            encode("backspace", mods, false).as_deref(),
            Some(b"\x1b\x7f".as_slice())
        );
    }

    #[test]
    fn control_letters_map_to_c0() {
        let mods = Mods {
            control: true,
            ..Mods::default()
        };
        for (i, ch) in ('a'..='z').enumerate() {
            assert_eq!(
                encode(&ch.to_string(), mods, false).unwrap(),
                [(i + 1) as u8]
            );
        }
        assert_eq!(encode("space", mods, false).unwrap(), [0]);
        assert_eq!(encode("tab", mods, false).unwrap(), b"\t");
        let alt_control = Mods { alt: true, ..mods };
        assert_eq!(encode("[", alt_control, false).unwrap(), b"\x1b\x1b");
        assert_eq!(encode("]", alt_control, false).unwrap(), b"\x1b\x1d");
        assert_eq!(encode("i", alt_control, false).unwrap(), b"\x1b\x09");
    }

    #[test]
    fn bookmark_control_digits_keep_legacy_terminal_bytes() {
        let mods = Mods {
            control: true,
            ..Mods::default()
        };
        for (digit, byte) in ('0'..='9').zip(*b"01\0\x1b\x1c\x1d\x1e\x1f\x7f9") {
            assert_eq!(encode(&digit.to_string(), mods, false), Some(vec![byte]));
        }
    }

    #[test]
    fn control_shifted_brackets_map_to_c0_with_optional_alt_prefix() {
        let control = Mods {
            control: true,
            ..Mods::default()
        };
        let alt_control = Mods {
            alt: true,
            ..control
        };
        for (key, byte) in [("{", 0x1b), ("|", 0x1c), ("}", 0x1d)] {
            assert_eq!(encode(key, control, false), Some(vec![byte]), "{key}");
            assert_eq!(
                encode(key, alt_control, false),
                Some(vec![0x1b, byte]),
                "{key}"
            );
        }
    }

    #[test]
    fn modified_arrows_use_xterm_parameters() {
        let mods = Mods {
            control: true,
            ..Mods::default()
        };
        assert_eq!(encode("left", mods, true).unwrap(), b"\x1b[1;5D");
        let mods = Mods {
            shift: true,
            alt: true,
            ..Mods::default()
        };
        assert_eq!(encode("left", mods, false).unwrap(), b"\x1b[1;4D");
    }

    #[test]
    fn function_keys_use_xterm_sequences() {
        for (i, expected) in [
            "\x1bOP", "\x1bOQ", "\x1bOR", "\x1bOS", "\x1b[15~", "\x1b[17~", "\x1b[18~", "\x1b[19~",
            "\x1b[20~", "\x1b[21~", "\x1b[23~", "\x1b[24~",
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                encode(&format!("f{}", i + 1), Mods::default(), false).unwrap(),
                expected.as_bytes()
            );
        }
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        let alt = Mods {
            alt: true,
            ..Mods::default()
        };
        assert_eq!(encode("f8", shift, false).unwrap(), b"\x1b[19;2~");
        assert_eq!(encode("f1", alt, false).unwrap(), b"\x1b[1;3P");
        assert_eq!(encode("enter", alt, false).unwrap(), b"\r");
    }

    #[test]
    fn option_arrows_move_by_word() {
        let mods = Mods {
            alt: true,
            ..Mods::default()
        };
        assert_eq!(encode("left", mods, false).unwrap(), b"\x1bb");
        assert_eq!(encode("right", mods, false).unwrap(), b"\x1bf");
        assert_eq!(encode("a", mods, false), None);
    }

    #[test]
    fn command_arrows_and_backspace_use_line_controls() {
        let mods = Mods {
            command: true,
            ..Mods::default()
        };
        assert_eq!(encode("left", mods, false).unwrap(), [1]);
        assert_eq!(encode("right", mods, false).unwrap(), [5]);
        assert_eq!(encode("backspace", mods, false).unwrap(), [21]);
        assert_eq!(encode("c", mods, false), None);
    }

    #[test]
    fn every_passthrough_keystroke_with_control_or_a_function_key_is_encoded() {
        for stroke in Keymap::default().terminal_passthrough() {
            if stroke.modifiers & CTRL != 0 || function_number(&stroke.key).is_some() {
                let mods = Mods {
                    shift: stroke.modifiers & SHIFT != 0,
                    alt: stroke.modifiers & ALT != 0,
                    control: stroke.modifiers & CTRL != 0,
                    command: false,
                };
                assert!(
                    encode(&stroke.key, mods, false).is_some(),
                    "{}",
                    stroke.keystroke()
                );
            }
        }
    }
}
