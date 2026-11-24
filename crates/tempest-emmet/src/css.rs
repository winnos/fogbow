use crate::parse::unexpected;
use crate::snippet::Builder;
use crate::{EmmetError, ErrorKind};

const PROPERTIES: &[(&str, &str)] = &[
    ("m", "margin"),
    ("mt", "margin-top"),
    ("mr", "margin-right"),
    ("mb", "margin-bottom"),
    ("ml", "margin-left"),
    ("p", "padding"),
    ("pt", "padding-top"),
    ("pr", "padding-right"),
    ("pb", "padding-bottom"),
    ("pl", "padding-left"),
    ("w", "width"),
    ("h", "height"),
    ("maw", "max-width"),
    ("mah", "max-height"),
    ("miw", "min-width"),
    ("mih", "min-height"),
    ("t", "top"),
    ("r", "right"),
    ("b", "bottom"),
    ("l", "left"),
    ("fz", "font-size"),
    ("fw", "font-weight"),
    ("lh", "line-height"),
    ("c", "color"),
    ("bg", "background"),
    ("bgc", "background-color"),
    ("bd", "border"),
    ("bdrs", "border-radius"),
    ("op", "opacity"),
    ("z", "z-index"),
    ("d", "display"),
    ("pos", "position"),
    ("fl", "float"),
    ("ov", "overflow"),
    ("ta", "text-align"),
    ("td", "text-decoration"),
    ("gap", "gap"),
    ("fx", "flex"),
];

const KEYWORDS: &[(&str, &str, &str)] = &[
    ("df", "display", "flex"),
    ("db", "display", "block"),
    ("dib", "display", "inline-block"),
    ("dn", "display", "none"),
    ("dg", "display", "grid"),
    ("posa", "position", "absolute"),
    ("posr", "position", "relative"),
    ("posf", "position", "fixed"),
    ("poss", "position", "sticky"),
    ("tac", "text-align", "center"),
    ("tal", "text-align", "left"),
    ("tar", "text-align", "right"),
    ("fwb", "font-weight", "bold"),
    ("ovh", "overflow", "hidden"),
];

const UNITS: &[(&str, &str)] = &[
    ("rem", "rem"),
    ("px", "px"),
    ("em", "em"),
    ("ex", "ex"),
    ("p", "%"),
    ("e", "em"),
    ("r", "rem"),
    ("x", "ex"),
    ("%", "%"),
];

pub(crate) fn render(input: &str, output: &mut Builder) -> Result<(), EmmetError> {
    let mut offset = 0_usize;
    for abbreviation in input.split('+') {
        if abbreviation.is_empty() {
            return Err(unexpected('+', offset.saturating_sub(1)));
        }
        if offset != 0 {
            output.push("\n", offset)?;
        }
        declaration(abbreviation, offset, output)?;
        offset += abbreviation.len() + 1;
    }
    Ok(())
}

fn declaration(abbreviation: &str, offset: usize, output: &mut Builder) -> Result<(), EmmetError> {
    let important = abbreviation.ends_with('!');
    let body = abbreviation.strip_suffix('!').unwrap_or(abbreviation);
    if let Some(&(_, property, keyword)) = KEYWORDS.iter().find(|&&(key, _, _)| key == body) {
        output.push(property, offset)?;
        output.push(": ", offset)?;
        output.push(keyword, offset)?;
    } else {
        let &(key, property) = PROPERTIES
            .iter()
            .filter(|&&(key, _)| body.starts_with(key))
            .max_by_key(|&&(key, _)| key.len())
            .ok_or_else(|| unknown(offset))?;
        output.push(property, offset)?;
        output.push(": ", offset)?;
        let values = &body[key.len()..];
        if values.is_empty() {
            output.tab_stop(offset)?;
        } else {
            write_values(values, offset + key.len(), property, output)?;
        }
    }
    if important {
        output.push(" !important", offset)?;
    }
    output.push(";", offset)
}

fn write_values(
    mut input: &str,
    mut offset: usize,
    property: &str,
    output: &mut Builder,
) -> Result<(), EmmetError> {
    loop {
        let rest = match input.as_bytes()[0] {
            b'a' => {
                output.push("auto", offset)?;
                &input[1..]
            }
            b'#' => {
                if !matches!(
                    property,
                    "color" | "background" | "background-color" | "border" | "text-decoration"
                ) {
                    return Err(unknown(offset));
                }
                let digits = take_ascii(&input[1..], u8::is_ascii_hexdigit);
                match digits.len() {
                    1 => {
                        output.push("#", offset)?;
                        for _ in 0..3 {
                            output.push(digits, offset)?;
                        }
                    }
                    3 | 6 => output.push(&input[..1 + digits.len()], offset)?,
                    _ => return Err(unknown(offset)),
                }
                &input[1 + digits.len()..]
            }
            _ => write_number(input, offset, property, output)?,
        };
        if rest.is_empty() {
            return Ok(());
        }
        offset += input.len() - rest.len();
        input = rest.strip_prefix('-').ok_or_else(|| unknown(offset))?;
        if input.is_empty() {
            return Err(unexpected('-', offset));
        }
        output.push(" ", offset)?;
        offset += 1;
    }
}

fn write_number<'a>(
    input: &'a str,
    offset: usize,
    property: &str,
    output: &mut Builder,
) -> Result<&'a str, EmmetError> {
    let unsigned = input.strip_prefix('-').unwrap_or(input);
    let whole = take_ascii(unsigned, u8::is_ascii_digit);
    let after_whole = &unsigned[whole.len()..];
    let fraction = after_whole
        .strip_prefix('.')
        .map(|s| take_ascii(s, u8::is_ascii_digit));
    if fraction == Some("") || whole.is_empty() && fraction.is_none() {
        return Err(unknown(offset));
    }
    let length = input.len() - unsigned.len() + whole.len() + fraction.map_or(0, |s| 1 + s.len());
    let (number, rest) = input.split_at(length);
    let explicit = UNITS
        .iter()
        .find_map(|&(key, unit)| rest.strip_prefix(key).map(|rest| (rest, unit)));
    let default = if matches!(
        property,
        "line-height"
            | "opacity"
            | "z-index"
            | "font-weight"
            | "flex"
            | "flex-grow"
            | "flex-shrink"
            | "order"
    ) {
        ""
    } else if fraction.is_some() {
        "em"
    } else {
        "px"
    };
    let (rest, unit) = explicit.unwrap_or((rest, default));
    output.push(number, offset)?;
    output.push(unit, offset)?;
    Ok(rest)
}

fn take_ascii(input: &str, predicate: impl Fn(&u8) -> bool) -> &str {
    let end = input
        .as_bytes()
        .iter()
        .take_while(|byte| predicate(byte))
        .count();
    &input[..end]
}

fn unknown(offset: usize) -> EmmetError {
    EmmetError {
        kind: ErrorKind::UnknownCssAbbreviation,
        offset,
    }
}
