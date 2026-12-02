//! Literal sRGB colours and their source ranges.
use std::ops::Range;
use tempest_text::Buffer;
use tree_sitter::Node;

use crate::TreeSnapshot;

/// sRGB channels and opacity in the range 0 through 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub alpha: f64,
}

impl Rgba {
    pub fn from_bytes([r, g, b, a]: [u8; 4]) -> Self {
        Self::new([r, g, b].map(|v| f64::from(v) / 255.), f64::from(a) / 255.)
    }

    pub fn to_bytes(self) -> [u8; 4] {
        [self.red, self.green, self.blue, self.alpha]
            .map(|v| (v.clamp(0., 1.) * 255.).round() as u8)
    }

    fn new([red, green, blue]: [f64; 3], alpha: f64) -> Self {
        Self {
            red,
            green,
            blue,
            alpha,
        }
    }

    fn hsl(self) -> [f64; 3] {
        let [r, g, b] = [self.red, self.green, self.blue];
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let light = (max + min) / 2.;
        let delta = max - min;
        if delta == 0. {
            return [0., 0., light];
        }
        let sector = if max == r {
            (g - b) / delta
        } else if max == g {
            (b - r) / delta + 2.
        } else {
            (r - g) / delta + 4.
        };
        [
            sector.rem_euclid(6.) * 60.,
            delta / (1. - (2. * light - 1.).abs()),
            light,
        ]
    }
}

#[derive(Clone, Copy)]
enum Form<'a> {
    Hex(&'a str),
    Function(Function<'a>),
    Named,
}

#[derive(Clone, Copy)]
struct Function<'a> {
    name: &'a str,
    hsl: bool,
    comma: bool,
    channels: [Number<'a>; 3],
    alpha: Option<Number<'a>>,
}

#[derive(Clone, Copy)]
struct Number<'a> {
    text: &'a str,
    unit: &'a str,
    value: f64,
}

impl<'a> Number<'a> {
    fn parse(text: &'a str) -> Option<Self> {
        let unit_at = ["%", "deg", "turn", "grad", "rad"]
            .into_iter()
            .find_map(|unit| {
                let at = text.len().checked_sub(unit.len())?;
                text.get(at..)?.eq_ignore_ascii_case(unit).then_some(at)
            })
            .unwrap_or(text.len());
        let (text, unit) = text.split_at(unit_at);
        let value: f64 = text.parse().ok()?;
        (value.is_finite() && !text.split(['e', 'E']).next()?.ends_with('.')).then_some(Self {
            text,
            unit,
            value,
        })
    }

    fn full_turn(self) -> f64 {
        if self.unit.eq_ignore_ascii_case("turn") {
            1.
        } else if self.unit.eq_ignore_ascii_case("grad") {
            400.
        } else if self.unit.eq_ignore_ascii_case("rad") {
            std::f64::consts::TAU
        } else {
            360.
        }
    }

    fn fractional(self, scale: f64) -> f64 {
        let divisor = if self.unit == "%" { 100. } else { scale };
        (self.value / divisor).clamp(0., 1.)
    }

    fn write(self, value: f64) -> String {
        let value = if self.unit == "%" {
            value * 100.
        } else {
            value
        };
        let mantissa = self.text.split(['e', 'E']).next().unwrap();
        // Preserve fractional turns and radians when writing a picked hue.
        let minimum_precision = if value != 0. && self.unit.eq_ignore_ascii_case("turn") {
            4
        } else if value != 0. && self.unit.eq_ignore_ascii_case("rad") {
            3
        } else {
            0
        };
        let precision = mantissa
            .split_once('.')
            .map_or(0, |(_, digits)| digits.len())
            .max(minimum_precision);
        let unit = self.unit;
        if self.text.contains('e') {
            format!("{value:.precision$e}{unit}")
        } else if self.text.contains('E') {
            format!("{value:.precision$E}{unit}")
        } else {
            format!("{value:.precision$}{unit}")
        }
    }
}

fn function_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

fn is_rgb(name: &str) -> bool {
    name.eq_ignore_ascii_case("rgb") || name.eq_ignore_ascii_case("rgba")
}

fn is_hsl(name: &str) -> bool {
    name.eq_ignore_ascii_case("hsl") || name.eq_ignore_ascii_case("hsla")
}

impl<'a> Function<'a> {
    fn parse(name: &'a str, args: &'a str) -> Option<Self> {
        let hsl = is_hsl(name);
        if !hsl && !is_rgb(name) {
            return None;
        }
        let comma = args.contains(',');
        let (channels, alpha) = if comma {
            let mut items = args
                .split(',')
                .map(|item| item.trim_matches(function_space));
            let channels = [items.next()?, items.next()?, items.next()?];
            let alpha = items.next();
            if items.next().is_some() {
                return None;
            }
            (channels, alpha)
        } else {
            let (base, alpha) = args.split_once('/').map_or((args, None), |(base, alpha)| {
                (base, Some(alpha.trim_matches(function_space)))
            });
            let mut items = base.split(function_space).filter(|item| !item.is_empty());
            let channels = [items.next()?, items.next()?, items.next()?];
            if items.next().is_some() {
                return None;
            }
            (channels, alpha)
        };
        let [x, y, z] = channels;
        let channels = [Number::parse(x)?, Number::parse(y)?, Number::parse(z)?];
        let [x, y, z] = channels;
        let valid = if hsl {
            x.unit != "%" && y.unit == "%" && z.unit == "%"
        } else {
            channels
                .iter()
                .all(|channel| matches!(channel.unit, "" | "%"))
                && (!comma || x.unit == y.unit && y.unit == z.unit)
        };
        let alpha = match alpha {
            Some(text) => {
                let number = Number::parse(text)?;
                if !matches!(number.unit, "" | "%") {
                    return None;
                }
                Some(number)
            }
            None => None,
        };
        valid.then_some(Self {
            name,
            hsl,
            comma,
            channels,
            alpha,
        })
    }

    fn rgba(self) -> Rgba {
        let alpha = self.alpha.map_or(1., |number| number.fractional(1.));
        if self.hsl {
            let [h, s, l] = self.channels;
            let full_turn = h.full_turn();
            let hue = h.value.rem_euclid(full_turn) / (full_turn / 12.);
            let s = s.fractional(1.);
            let l = l.fractional(1.);
            let a = s * l.min(1. - l);
            return Rgba::new(
                [0., 8., 4.].map(|offset| {
                    let k = (offset + hue) % 12.;
                    l - a * (k - 3.).min(9. - k).clamp(-1., 1.)
                }),
                alpha,
            );
        }
        Rgba::new(self.channels.map(|number| number.fractional(255.)), alpha)
    }

    fn write(self, picked: Rgba) -> String {
        let mut name = self.name.to_owned();
        let default_alpha = Number {
            text: "0.000",
            unit: "",
            value: 1.,
        };
        let alpha = self.alpha.or((picked.alpha < 1.).then_some(default_alpha));
        if self.comma && self.alpha.is_none() && alpha.is_some() && self.name.len() == 3 {
            name.push(if self.name.ends_with(|ch: char| ch.is_ascii_uppercase()) {
                'A'
            } else {
                'a'
            });
        }
        let values = if self.hsl {
            picked.hsl()
        } else {
            [picked.red, picked.green, picked.blue]
        };
        let channels = std::array::from_fn::<_, 3, _>(|i| {
            let number = self.channels[i];
            let scale = if self.hsl && i == 0 {
                number.full_turn() / 360.
            } else if !self.hsl && number.unit.is_empty() {
                255.
            } else {
                1.
            };
            number.write(values[i] * scale)
        });
        let separator = if self.comma { ", " } else { " " };
        let mut result = format!("{name}({}", channels.join(separator));
        if let Some(alpha) = alpha {
            result.push_str(if self.comma { ", " } else { " / " });
            result.push_str(&alpha.write(picked.alpha.clamp(0., 1.)));
        }
        result.push(')');
        result
    }
}

fn parse_form(text: &str, names: bool) -> Option<(Rgba, Form<'_>)> {
    if let Some(hex) = text.strip_prefix('#') {
        let mut channels = [255; 4];
        let digits = match hex.len() {
            3 | 4 => 1,
            6 | 8 => 2,
            _ => return None,
        };
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        for (i, ch) in channels.iter_mut().take(hex.len() / digits).enumerate() {
            let value = u8::from_str_radix(&hex[i * digits..(i + 1) * digits], 16).ok()?;
            *ch = if digits == 1 { value * 17 } else { value };
        }
        Some((Rgba::from_bytes(channels), Form::Hex(hex)))
    } else if let Some((name, args)) = text.split_once('(') {
        let function = Function::parse(name, args.strip_suffix(')')?)?;
        Some((function.rgba(), Form::Function(function)))
    } else if names {
        let rgb = named(text)?;
        Some((rgb, Form::Named))
    } else {
        None
    }
}

/// Parse a stylesheet colour literal, including CSS colour names.
pub fn parse(text: &str) -> Option<Rgba> {
    parse_form(text, true).map(|(rgba, _)| rgba)
}

/// Parse whole script string content. Names such as `red` remain ordinary strings.
pub fn parse_script(text: &str) -> Option<Rgba> {
    parse_form(text, false).map(|(rgba, _)| rgba)
}

/// Format a replacement for the contents of one literal, preserving its notation.
pub fn write(original: &str, picked: Rgba) -> Option<String> {
    let (rgba, form) = parse_form(original, true)?;
    if rgba == picked {
        return Some(original.to_owned());
    }
    match form {
        Form::Hex(hex) => Some(write_hex(hex, picked, false)),
        Form::Function(function) => Some(function.write(picked)),
        Form::Named => Some(
            name_for_color(picked)
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    write_hex("", picked, original.eq_ignore_ascii_case("transparent"))
                }),
        ),
    }
}

fn write_hex(original: &str, picked: Rgba, keep_alpha: bool) -> String {
    let bytes = picked.to_bytes();
    let alpha = keep_alpha || matches!(original.len(), 4 | 8) || picked.alpha < 1.;
    let channels = &bytes[..if alpha { 4 } else { 3 }];
    let short = (original.len() == 4 || original.len() == 3 && !alpha)
        && channels.iter().all(|v| v >> 4 == v & 15);
    let upper = original
        .bytes()
        .find(u8::is_ascii_alphabetic)
        .is_some_and(|v| v.is_ascii_uppercase());
    let mut result = String::from("#");
    const LOWER: &[u8] = b"0123456789abcdef";
    const UPPER: &[u8] = b"0123456789ABCDEF";
    let same_width = original.len() == channels.len() * if short { 1 } else { 2 };
    for &channel in channels {
        let nibbles = [channel >> 4, channel & 15];
        for &nibble in &nibbles[..if short { 1 } else { 2 }] {
            let upper = original
                .as_bytes()
                .get(result.len() - 1)
                .filter(|v| same_width && v.is_ascii_alphabetic())
                .map_or(upper, u8::is_ascii_uppercase);
            result.push(char::from(
                if upper { UPPER } else { LOWER }[usize::from(nibble)],
            ));
        }
    }
    result
}

#[derive(Clone, Debug, PartialEq)]
pub struct Literal {
    /// The complete literal, excluding script string delimiters.
    pub range: Range<usize>,
    pub rgba: Rgba,
}

/// Visit only the branches intersecting the requested source window.
pub fn scan(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    language: &str,
    window: Range<usize>,
) -> Vec<Literal> {
    let stylesheet = match language {
        "css" | "scss" | "less" => true,
        "typescript" | "tsx" | "javascript" => false,
        _ => return Vec::new(),
    };
    let mut found = Vec::new();
    if window.is_empty() {
        return found;
    }
    let mut cursor = tree.0.walk();
    loop {
        let node = cursor.node();
        if node.start_byte() < window.end
            && node.end_byte() > window.start
            && visit(node, buffer, stylesheet, &window, &mut found)
            && cursor.goto_first_child_for_byte(window.start).is_some()
        {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return found;
            }
        }
        // Siblings are ordered, as are the ancestors' next siblings.
        if cursor.node().start_byte() >= window.end {
            return found;
        }
    }
}

/// Return whether the children can contain another eligible literal.
fn visit(
    node: Node<'_>,
    buffer: &Buffer,
    stylesheet: bool,
    window: &Range<usize>,
    found: &mut Vec<Literal>,
) -> bool {
    let mut range = node.byte_range();
    let kind = node.kind();
    if stylesheet {
        match kind {
            "call_expression" => {
                let Some(name) = node.named_child(0) else {
                    return false;
                };
                let name = name.byte_range();
                if name.len() > "oklch".len() {
                    return true;
                }
                let Ok(name) = buffer.slice(name) else {
                    return false;
                };
                let name = name.to_string();
                if ["url", "var", "hwb", "lab", "lch", "oklab", "oklch", "color"]
                    .iter()
                    .any(|excluded| name.eq_ignore_ascii_case(excluded))
                {
                    return false;
                }
                if !is_rgb(&name) && !is_hsl(&name) {
                    return true;
                }
            }
            "plain_value" | "color_value" => {}
            "string_value" | "interpolation" => return false,
            _ => return true,
        }
        if !in_declaration_value(node) {
            return false;
        }
        if kind == "color_value"
            && buffer
                .slice(range.end..buffer.len_bytes())
                .ok()
                .and_then(|tail| tail.chunks().next()?.chars().next())
                .is_some_and(|ch| {
                    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '\\') || !ch.is_ascii()
                })
        {
            return false;
        }
    } else {
        if !matches!(kind, "string" | "template_string") {
            return true;
        }
        if range.len() < 2
            || range.start + 1 < window.start
            || range.end - 1 > window.end
            || node.has_error()
        {
            return false;
        }
        let Some(opening) = node.child(0) else {
            return false;
        };
        let Some(closing) = node.child(node.child_count() - 1) else {
            return false;
        };
        if !matches!(opening.kind(), "'" | "\"" | "`") || opening.kind() != closing.kind() {
            return false;
        }
        range = opening.end_byte()..closing.start_byte();
    }
    if range.start >= window.start
        && range.end <= window.end
        && let Ok(text) = buffer.slice(range.clone())
    {
        let text = text.to_string();
        let rgba = if stylesheet {
            parse(&text)
        } else {
            parse_script(&text)
        };
        if let Some(rgba) = rgba {
            found.push(Literal { range, rgba });
        }
    }
    false
}

fn in_declaration_value(mut node: Node<'_>) -> bool {
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "declaration" | "last_declaration" => {
                return parent
                    .named_child(0)
                    .is_some_and(|property| node.start_byte() >= property.end_byte());
            }
            "block" | "ERROR" => return false,
            _ => node = parent,
        }
    }
    false
}

fn named(name: &str) -> Option<Rgba> {
    if name.eq_ignore_ascii_case("transparent") {
        return Some(Rgba::from_bytes([0; 4]));
    }
    let name = std::borrow::Cow::from(name);
    let name = if name.bytes().any(|b| b.is_ascii_uppercase()) {
        name.to_ascii_lowercase().into()
    } else {
        name
    };
    NAMED_COLORS
        .binary_search_by_key(&name.as_ref(), |&(name, _)| name)
        .ok()
        .map(|index| named_rgb(NAMED_COLORS[index].1))
}

fn name_for_color(color: Rgba) -> Option<&'static str> {
    if color == Rgba::from_bytes([0; 4]) {
        return Some("transparent");
    }
    if color.alpha != 1. {
        return None;
    }
    let [r, g, b, _] = color.to_bytes();
    let rgb = u32::from_be_bytes([0, r, g, b]);
    if named_rgb(rgb) != color {
        return None;
    }
    NAMED_COLORS
        .iter()
        .find_map(|&(name, value)| (value == rgb).then_some(name))
}

fn named_rgb(rgb: u32) -> Rgba {
    let [_, r, g, b] = rgb.to_be_bytes();
    Rgba::from_bytes([r, g, b, 255])
}

// CSS Color 4, §6.1, https://www.w3.org/TR/css-color-4/#named-colors
const NAMED_COLORS: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xa9a9a9),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("grey", 0x808080),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];
