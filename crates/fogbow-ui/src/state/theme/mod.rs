//! Strict, toolkit-independent Squall theme data.
use serde::{Deserialize, Deserializer, de::Error};

mod contrast;
mod tokens;
pub use contrast::{ContrastPair, contrast_ratio};
pub use tokens::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub [u8; 4]);

impl Color {
    pub fn parse(value: &str) -> Result<Self, String> {
        let hex = value.strip_prefix('#').ok_or("colour must start with #")?;
        if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("invalid colour: {value}"));
        }
        let mut bytes = [0, 0, 0, 255];
        for (index, byte) in bytes.iter_mut().take(hex.len() / 2).enumerate() {
            *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16)
                .map_err(|error| error.to_string())?;
        }
        Ok(Self(bytes))
    }
}
impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::parse(&String::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyntaxStyle {
    pub color: Color,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItalicSyntaxStyle {
    pub color: Color,
    pub italic: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ring {
    pub width: f32,
    pub color: Color,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub offset: [f32; 2],
    pub blur: f32,
    pub color: Color,
    pub ring: Ring,
}
impl Shadow {
    pub fn parse(value: &str) -> Result<Self, String> {
        fn length(s: &str) -> Result<f32, String> {
            s.strip_suffix("px")
                .unwrap_or(s)
                .parse::<f32>()
                .map_err(|error| error.to_string())
                .and_then(|n| {
                    if n.is_finite() {
                        Ok(n)
                    } else {
                        Err("nonfinite length".into())
                    }
                })
        }
        let (shadow, ring) = value.split_once(',').ok_or("shadow needs a ring")?;
        let shadow = shadow.split_whitespace().collect::<Vec<_>>();
        let ring = ring.split_whitespace().collect::<Vec<_>>();
        if shadow.len() != 4 || ring.len() != 5 || ring[..3] != ["0", "0", "0"] {
            return Err(format!("unsupported shadow: {value}"));
        }
        let result = Self {
            offset: [length(shadow[0])?, length(shadow[1])?],
            blur: length(shadow[2])?,
            color: Color::parse(shadow[3])?,
            ring: Ring {
                width: length(ring[3])?,
                color: Color::parse(ring[4])?,
            },
        };
        if result.blur < 0. || result.ring.width < 0. {
            return Err("negative blur or ring".into());
        }
        Ok(result)
    }
}
impl<'de> Deserialize<'de> for Shadow {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::parse(&String::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    Dark,
    Light,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    pub appearance: Appearance,
    pub color: Colors,
    pub syntax: Syntax,
    pub shadow: Shadows,
}
impl Theme {
    pub fn source(appearance: Appearance) -> &'static str {
        match appearance {
            Appearance::Dark => include_str!("../../../theme/squall-dark.json"),
            Appearance::Light => include_str!("../../../theme/squall-light.json"),
        }
    }
    pub fn load(appearance: Appearance) -> Result<Self, serde_json::Error> {
        serde_json::from_str(Self::source(appearance))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scales {
    pub font: Fonts,
    #[serde(rename = "type")]
    pub typography: TypeScale,
    pub space: Space,
    pub radius: Radius,
    pub border: Border,
    pub motion: Motion,
    pub metric: Metric,
}
impl Scales {
    pub const SOURCE: &str = include_str!("../../../theme/scales.json");
    pub fn load() -> Result<Self, serde_json::Error> {
        serde_json::from_str(Self::SOURCE)
    }
}

pub(crate) struct CheckboxColors {
    pub border: Color,
    pub fill: Option<Color>,
    pub glyph: Color,
}

impl Colors {
    pub(crate) fn checkbox_colors(&self, checked: bool, enabled: bool) -> CheckboxColors {
        CheckboxColors {
            border: if !enabled {
                self.checkbox_border_disabled
            } else if checked {
                self.focus_ring
            } else {
                self.checkbox_border
            },
            fill: checked.then_some(if enabled {
                self.checkbox_fill_checked
            } else {
                self.fill_selected
            }),
            glyph: if enabled {
                self.checkbox_glyph_checked
            } else {
                self.text_disabled
            },
        }
    }
}

#[cfg(test)]
mod tests;
