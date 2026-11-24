use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use crate::{Class, ClassMode, ComposesFrom, Composition, Dialect, Location};

pub(crate) fn classes(text: &str, dialect: Dialect) -> Vec<Class> {
    let lines: Vec<_> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(index, _)| index + 1))
        .collect();
    let mut classes: Vec<Class> = Vec::new();
    let mut by_name: HashMap<(String, ClassMode), usize> = HashMap::new();
    let mut blocks = Vec::new();
    let mut prelude = Vec::new();
    let mut parentheses = 0usize;
    for token in stylesheet_tokens(text, dialect) {
        match token.kind {
            Kind::Punct('(') => parentheses += 1,
            Kind::Punct(')') => parentheses = parentheses.saturating_sub(1),
            Kind::Punct('{') if parentheses == 0 => {
                let current = blocks.last();
                let parent = current.and_then(Block::rule);
                let block = match block_prelude(&prelude, dialect, current) {
                    Prelude::Skip => Block::Skipped,
                    Prelude::Group { inherit } => Block::Group(parent.filter(|_| inherit).cloned()),
                    Prelude::Style { selector, inherit } => {
                        let tails = parent.filter(|_| inherit).map(|rule| &rule.tails);
                        let (occurrences, tails) = selector_classes(selector, tails, dialect);
                        if tails.modes.0 == [false; 2] {
                            Block::Skipped
                        } else {
                            let mut rule_classes = HashSet::new();
                            for (name, mode, range) in occurrences {
                                let line = lines.partition_point(|&start| start <= range.start) - 1;
                                let location = Location {
                                    column: range.start - lines[line],
                                    range,
                                    line,
                                };
                                let index =
                                    *by_name.entry((name.to_string(), mode)).or_insert_with(|| {
                                        let index = classes.len();
                                        classes.push(Class {
                                            name: name.to_string(),
                                            mode,
                                            locations: Vec::new(),
                                            compositions: Vec::new(),
                                        });
                                        index
                                    });
                                classes[index].locations.push(location);
                                rule_classes.insert(index);
                            }
                            Block::Rule(Rc::new(Rule {
                                tails,
                                classes: rule_classes,
                            }))
                        }
                    }
                };
                blocks.push(block);
                prelude.clear();
                continue;
            }
            Kind::Punct('}' | ';') if parentheses == 0 => {
                record_composition(&mut classes, blocks.last(), &prelude, text);
                if token.kind == Kind::Punct('}') {
                    blocks.pop();
                }
                prelude.clear();
                continue;
            }
            _ => {}
        }
        prelude.push(token);
    }
    record_composition(&mut classes, blocks.last(), &prelude, text);
    classes
}

fn stylesheet_tokens(text: &str, dialect: Dialect) -> Vec<Token> {
    let mut lexer = Lexer::new(text, dialect);
    let mut tokens: Vec<Token> = Vec::new();
    let mut opens = Vec::new();
    while let Some(token) = lexer.next() {
        match token.kind {
            Kind::Punct('(') => opens.push(tokens.len()),
            Kind::Punct(')') => {
                opens.pop();
            }
            _ => {}
        }
        tokens.push(token);
    }
    // Only matched groups can shield block and declaration boundaries.
    for index in opens {
        tokens[index].kind = Kind::UnclosedGroup;
    }
    tokens
}

enum Block {
    Skipped,
    Group(Option<Rc<Rule>>),
    Rule(Rc<Rule>),
}

impl Block {
    fn rule(&self) -> Option<&Rc<Rule>> {
        match self {
            Self::Skipped => None,
            Self::Group(rule) => rule.as_ref(),
            Self::Rule(rule) => Some(rule),
        }
    }
}

struct Rule {
    tails: Tails,
    classes: HashSet<usize>,
}

fn record_composition(classes: &mut [Class], block: Option<&Block>, tokens: &[Token], text: &str) {
    let Some(rule) = block.and_then(Block::rule) else {
        return;
    };
    let mut tokens = tokens.iter().filter(|token| token.kind != Kind::Space);
    if tokens.next().and_then(Token::ident) != Some("composes")
        || !tokens
            .next()
            .is_some_and(|token| token.kind == Kind::Punct(':'))
    {
        return;
    }
    let tokens: Vec<_> = tokens.collect();
    let Some(composition) = composition(&tokens, text) else {
        return;
    };
    for &index in &rule.classes {
        classes[index].compositions.push(composition.clone());
    }
}

fn composition(tokens: &[&Token], text: &str) -> Option<Composition> {
    let (names, from) = match tokens {
        [names @ .., from, source] if !names.is_empty() && from.ident() == Some("from") => {
            let from = if source.ident() == Some("global") {
                ComposesFrom::Global
            } else if source.kind == Kind::Quoted {
                let inner = &text[source.range.start + 1..source.range.end - 1];
                ComposesFrom::File(decode_string(inner))
            } else {
                return None;
            };
            (names, from)
        }
        [] => return None,
        names => (names, ComposesFrom::Local),
    };
    let names = names
        .iter()
        .map(|token| token.ident().map(str::to_owned))
        .collect::<Option<_>>()?;
    Some(Composition { names, from })
}

fn decode_string(text: &str) -> String {
    let mut lexer = Lexer {
        text,
        offset: 0,
        dialect: Dialect::Css,
    };
    let mut decoded = String::new();
    while let Some(ch) = lexer.bump() {
        if ch != '\\' {
            decoded.push(ch);
        } else if lexer.rest().starts_with(['\r', '\n', '\x0c']) {
            if lexer.bump() == Some('\r') && lexer.rest().starts_with('\n') {
                lexer.bump();
            }
        } else {
            decoded.push(lexer.escape());
        }
    }
    decoded
}

enum Prelude<'a> {
    Skip,
    Group {
        inherit: bool,
    },
    Style {
        selector: &'a [Token],
        inherit: bool,
    },
}

fn block_prelude<'a>(
    tokens: &'a [Token],
    dialect: Dialect,
    current: Option<&Block>,
) -> Prelude<'a> {
    if matches!(current, Some(Block::Skipped))
        || tokens
            .iter()
            .any(|token| matches!(token.kind, Kind::Interpolation | Kind::UnclosedGroup))
    {
        return Prelude::Skip;
    }
    let tokens = trim_space(tokens);
    if let [at, name, rest @ ..] = tokens
        && at.kind == Kind::Punct('@')
        && at.range.end == name.range.start
        && let Some(name) = name.ident()
    {
        return match name {
            "media" | "supports" | "container" | "layer" | "document" | "starting-style"
            | "scope" => Prelude::Group { inherit: true },
            "include" | "if" | "else" | "each" | "for" | "while" if dialect == Dialect::Scss => {
                Prelude::Group { inherit: true }
            }
            "at-root" if dialect == Dialect::Scss => {
                let selector = trim_space(rest);
                if selector.is_empty() || selector[0].kind == Kind::Punct('(') {
                    Prelude::Group { inherit: false }
                } else {
                    Prelude::Style {
                        selector,
                        inherit: false,
                    }
                }
            }
            _ => Prelude::Skip,
        };
    }
    if (dialect == Dialect::Less && less_mixin_definition(tokens)) || custom_property(tokens) {
        return Prelude::Skip;
    }
    if dialect != Dialect::Css
        && let [parent, rest @ ..] = tokens
        && parent.kind == Kind::Punct('&')
        && trim_space(rest).is_empty()
    {
        // A bare parent selector reuses the enclosing rule's selector and classes.
        return Prelude::Group { inherit: true };
    }
    Prelude::Style {
        selector: tokens,
        inherit: true,
    }
}

fn trim_space(tokens: &[Token]) -> &[Token] {
    let first = tokens
        .iter()
        .position(|token| token.kind != Kind::Space)
        .unwrap_or(tokens.len());
    &tokens[first..]
}

fn less_mixin_definition(tokens: &[Token]) -> bool {
    matches!(tokens, [prefix, name, rest @ ..]
        if matches!(prefix.kind, Kind::Punct('.' | '#'))
            && prefix.range.end == name.range.start
            && name.ident().is_some()
            && trim_space(rest).first().is_some_and(|token| token.kind == Kind::Punct('(')))
}

fn custom_property(tokens: &[Token]) -> bool {
    matches!(tokens, [name, rest @ ..]
        if name.ident().is_some_and(|name| name.starts_with("--"))
            && trim_space(rest).first().is_some_and(|token| token.kind == Kind::Punct(':')))
}

const MAX_PARENT_CLASSES: usize = 256;

#[derive(Clone, Copy, Default)]
struct Modes([bool; 2]);

impl Modes {
    fn only(mode: ClassMode) -> Self {
        let mut modes = Self::default();
        modes.insert(mode);
        modes
    }

    fn insert(&mut self, mode: ClassMode) {
        self.0[usize::from(mode == ClassMode::Global)] = true;
    }

    fn iter(self) -> impl Iterator<Item = ClassMode> {
        [ClassMode::Local, ClassMode::Global]
            .into_iter()
            .zip(self.0)
            .filter_map(|(mode, present)| present.then_some(mode))
    }

    fn extend(&mut self, modes: Self) {
        for mode in modes.iter() {
            self.insert(mode);
        }
    }
}

type Tail = (Rc<str>, ClassMode);
type Occurrence = (Rc<str>, ClassMode, Range<usize>);

// Only the final simple selector and trailing scope of each alternative are
// needed to form a suffix. Retaining full resolved selectors would multiply
// comma alternatives at every level.
#[derive(Default)]
struct Tails {
    classes: Vec<Tail>,
    seen: HashSet<Tail>,
    modes: Modes,
    non_class: bool,
    overflowed: bool,
}

impl Tails {
    fn insert(&mut self, tail: Tail) {
        if self.overflowed || !self.seen.insert(tail.clone()) {
            return;
        }
        if self.classes.len() == MAX_PARENT_CLASSES {
            self.overflow();
        } else {
            self.classes.push(tail);
        }
    }

    fn overflow(&mut self) {
        self.overflowed = true;
        self.classes.clear();
        self.seen.clear();
    }
}

enum Last<'a> {
    Other,
    Class(Rc<str>),
    Parent(&'a Tails),
    Suffix(Vec<Tail>),
}

#[derive(Clone, Copy)]
struct Scope {
    initial: Modes,
    modes: Modes,
    initial_override: Option<ClassMode>,
    mode_override: Option<ClassMode>,
}

impl Scope {
    fn new(modes: Modes, mode_override: Option<ClassMode>) -> Self {
        Self {
            initial: modes,
            modes,
            initial_override: mode_override,
            mode_override,
        }
    }

    fn reset(&mut self) {
        self.modes = self.initial;
        self.mode_override = self.initial_override;
    }

    fn set(&mut self, mode: ClassMode) {
        self.modes = Modes::only(mode);
        self.mode_override = Some(mode);
    }
}

fn selector_classes(
    tokens: &[Token],
    parent: Option<&Tails>,
    dialect: Dialect,
) -> (Vec<Occurrence>, Tails) {
    let mut occurrences = Vec::new();
    let mut tails = Tails::default();
    let mut parentheses = 0usize;
    let mut start = 0;
    for (index, token) in tokens.iter().enumerate() {
        match token.kind {
            Kind::Punct('(') => parentheses += 1,
            Kind::Punct(')') => parentheses = parentheses.saturating_sub(1),
            Kind::Punct(',') if parentheses == 0 => {
                scan_alternative(
                    &tokens[start..index],
                    parent,
                    dialect,
                    &mut occurrences,
                    &mut tails,
                );
                start = index + 1;
            }
            _ => {}
        }
    }
    scan_alternative(
        &tokens[start..],
        parent,
        dialect,
        &mut occurrences,
        &mut tails,
    );
    (occurrences, tails)
}

fn scan_alternative(
    tokens: &[Token],
    parent: Option<&Tails>,
    dialect: Dialect,
    occurrences: &mut Vec<Occurrence>,
    tails: &mut Tails,
) {
    if dialect == Dialect::Scss
        && tokens.windows(2).any(|pair| {
            pair[0].kind == Kind::Punct('%')
                && pair[0].range.end == pair[1].range.start
                && pair[1].ident().is_some()
        })
    {
        return;
    }
    let local = Modes::only(ClassMode::Local);
    let parent_modes = parent.map_or(local, |parent| parent.modes);
    let explicit = tokens.iter().any(|token| token.kind == Kind::Punct('&'));
    let (modes, mut last) = if explicit {
        (local, Last::Other)
    } else {
        (parent_modes, parent.map_or(Last::Other, Last::Parent))
    };
    let mut scopes = vec![Some(Scope::new(modes, None))];
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        index += 1;
        let outer = scopes.len() == 1;
        let scope = scopes.last_mut().expect("outer selector scope");
        let next = tokens
            .get(index)
            .filter(|next| token.range.end == next.range.start);
        match token.kind {
            Kind::Punct(')') if !outer => {
                scopes.pop();
            }
            Kind::Punct('(') => {
                scopes.push(None);
                if outer {
                    last = Last::Other;
                }
            }
            _ => {
                let Some(scope) = scope else { continue };
                match token.kind {
                    Kind::Space => {}
                    Kind::Punct(',') => scope.reset(),
                    Kind::Punct(':') => {
                        let name = next.and_then(Token::ident);
                        let mode = name.and_then(scope_mode);
                        if let Some(name) = name {
                            index += 1;
                            let function = tokens.get(index).is_some_and(|open| {
                                open.kind == Kind::Punct('(')
                                    && tokens[index - 1].range.end == open.range.start
                            });
                            if function {
                                index += 1;
                                let nested = if let Some(mode) = mode {
                                    Some(Scope::new(Modes::only(mode), Some(mode)))
                                } else if matches!(name, "not" | "is" | "where" | "has") {
                                    Some(Scope::new(scope.modes, scope.mode_override))
                                } else {
                                    None
                                };
                                scopes.push(nested);
                            } else if let Some(mode) = mode {
                                scope.set(mode);
                                continue;
                            }
                        }
                        if outer {
                            last = Last::Other;
                        }
                    }
                    Kind::Punct('.') => {
                        if let Some(name) = next.and_then(Token::ident) {
                            let name = Rc::<str>::from(name);
                            let range = token.range.start..tokens[index].range.end;
                            index += 1;
                            for mode in scope.modes.iter() {
                                occurrences.push((name.clone(), mode, range.clone()));
                            }
                            if outer {
                                last = Last::Class(name);
                            }
                        }
                    }
                    Kind::Punct('&') => {
                        if scope.mode_override.is_none() {
                            scope.modes = parent_modes;
                        }
                        let resolved = if let Some(suffix) = next.and_then(Token::ident) {
                            let range = token.range.start..tokens[index].range.end;
                            index += 1;
                            if dialect == Dialect::Css {
                                Last::Other
                            } else {
                                expand_suffix(
                                    parent,
                                    suffix,
                                    scope.mode_override,
                                    range,
                                    occurrences,
                                )
                            }
                        } else {
                            parent.map_or(Last::Other, Last::Parent)
                        };
                        if outer {
                            last = resolved;
                        }
                    }
                    _ if outer => last = Last::Other,
                    _ => {}
                }
            }
        }
    }
    let scope = scopes[0].expect("outer selector scope");
    tails.modes.extend(scope.modes);
    match last {
        Last::Class(name) => {
            for mode in scope.modes.iter() {
                tails.insert((name.clone(), mode));
            }
        }
        Last::Parent(parent) => {
            tails.non_class |= parent.non_class;
            if parent.overflowed {
                tails.overflow();
            }
            for (name, mode) in &parent.classes {
                tails.insert((name.clone(), scope.mode_override.unwrap_or(*mode)));
            }
        }
        Last::Suffix(expanded) => {
            for (name, mode) in expanded {
                tails.insert((name, scope.mode_override.unwrap_or(mode)));
            }
        }
        Last::Other => tails.non_class = true,
    }
}

fn expand_suffix<'a>(
    parent: Option<&'a Tails>,
    suffix: &str,
    mode_override: Option<ClassMode>,
    range: Range<usize>,
    occurrences: &mut Vec<Occurrence>,
) -> Last<'a> {
    let Some(parent) = parent.filter(|parent| !parent.overflowed) else {
        return Last::Other;
    };
    let mut expanded = Vec::new();
    let mut seen = HashSet::new();
    for (base, mode) in &parent.classes {
        let mode = mode_override.unwrap_or(*mode);
        let name = Rc::<str>::from(format!("{base}{suffix}"));
        if seen.insert((name.clone(), mode)) {
            occurrences.push((name.clone(), mode, range.clone()));
            expanded.push((name, mode));
        }
    }
    if expanded.is_empty() {
        Last::Other
    } else {
        Last::Suffix(expanded)
    }
}

fn scope_mode(name: &str) -> Option<ClassMode> {
    match name {
        "global" => Some(ClassMode::Global),
        "local" => Some(ClassMode::Local),
        _ => None,
    }
}

#[derive(PartialEq)]
enum Kind {
    Ident(String),
    Punct(char),
    Space,
    Opaque,
    UnclosedGroup,
    Quoted,
    Interpolation,
}

struct Token {
    kind: Kind,
    range: Range<usize>,
}

impl Token {
    fn ident(&self) -> Option<&str> {
        match &self.kind {
            Kind::Ident(name) => Some(name),
            _ => None,
        }
    }
}

struct Lexer<'a> {
    text: &'a str,
    offset: usize,
    dialect: Dialect,
}

impl<'a> Lexer<'a> {
    fn new(text: &'a str, dialect: Dialect) -> Self {
        Self {
            text,
            dialect,
            offset: if text.starts_with('\u{feff}') {
                '\u{feff}'.len_utf8()
            } else {
                0
            },
        }
    }

    fn rest(&self) -> &'a str {
        &self.text[self.offset..]
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.rest().chars().next()?;
        self.offset += ch.len_utf8();
        Some(ch)
    }

    fn next(&mut self) -> Option<Token> {
        let start = self.offset;
        if self.comment() {
            return Some(Token {
                kind: Kind::Space,
                range: start..self.offset,
            });
        }
        let rest = self.rest();
        let ch = self.bump()?;
        let kind = if self.dialect != Dialect::Css
            && matches!(ch, '#' | '@')
            && self.rest().starts_with('{')
        {
            self.bump();
            self.interpolation();
            Kind::Interpolation
        } else if css_space(ch) {
            Kind::Space
        } else if matches!(ch, '\'' | '"') {
            if self.quoted(ch) {
                Kind::Quoted
            } else {
                Kind::Opaque
            }
        } else if ch == '[' {
            self.group(']')
        } else if starts_ident(rest) {
            self.offset = start;
            let name = self.ident();
            // Less also permits a mixin literally named `.url()` or `#url()`.
            let mixin = self.dialect == Dialect::Less && self.text[..start].ends_with(['.', '#']);
            if name.eq_ignore_ascii_case("url") && self.rest().starts_with('(') && !mixin {
                self.bump();
                self.group(')')
            } else {
                Kind::Ident(name)
            }
        } else {
            Kind::Punct(ch)
        };
        Some(Token {
            kind,
            range: start..self.offset,
        })
    }

    fn quoted(&mut self, quote: char) -> bool {
        while let Some(ch) = self.rest().chars().next() {
            match ch {
                '\n' | '\r' | '\x0c' => break,
                '\\' => {
                    self.bump();
                    if self.bump() == Some('\r') && self.rest().starts_with('\n') {
                        self.bump();
                    }
                }
                ch => {
                    self.bump();
                    if ch == quote {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn comment(&mut self) -> bool {
        let rest = self.rest();
        if let Some(comment) = rest.strip_prefix("/*") {
            self.offset += 2 + comment.find("*/").map_or(comment.len(), |end| end + 2);
            true
        } else if self.dialect != Dialect::Css
            && let Some(comment) = rest.strip_prefix("//")
        {
            self.offset += 2 + comment.find(['\n', '\r']).unwrap_or(comment.len());
            true
        } else {
            false
        }
    }

    fn group(&mut self, end: char) -> Kind {
        let mut boundary = None;
        loop {
            // An unquoted URL can contain slashes as ordinary characters.
            if end == ']' && self.comment() {
                continue;
            }
            let start = self.offset;
            match self.bump() {
                Some(ch) if ch == end => return Kind::Opaque,
                Some('{' | '}' | ';') => {
                    boundary.get_or_insert(start);
                    if end == ']' {
                        break;
                    }
                }
                Some('(') if end == ')' => {
                    // An unescaped opening parenthesis cannot occur in a URL.
                    self.offset = start;
                    break;
                }
                Some(quote @ ('\'' | '"')) => {
                    self.quoted(quote);
                }
                Some('\\') => {
                    self.bump();
                }
                Some(_) => {}
                None => break,
            }
        }
        if let Some(boundary) = boundary {
            self.offset = boundary;
        }
        Kind::UnclosedGroup
    }

    fn interpolation(&mut self) {
        let mut depth = 1;
        while depth > 0 {
            if self.comment() {
                continue;
            }
            match self.bump() {
                Some('{') => depth += 1,
                Some('}') => depth -= 1,
                Some(quote @ ('\'' | '"')) => {
                    self.quoted(quote);
                }
                Some('\\') => {
                    self.bump();
                }
                Some(_) => {}
                None => break,
            }
        }
    }

    fn ident(&mut self) -> String {
        let mut name = String::new();
        while let Some(ch) = self.rest().chars().next() {
            if ch == '\\' && valid_escape(self.rest()) {
                self.bump();
                name.push(self.escape());
            } else if name_start(ch) || ch == '-' || ch.is_ascii_digit() {
                name.push(ch);
                self.bump();
            } else {
                break;
            }
        }
        name
    }

    fn escape(&mut self) -> char {
        let mut value = 0;
        let mut digits = 0;
        while digits < 6 {
            let Some(digit) = self.rest().chars().next().and_then(|ch| ch.to_digit(16)) else {
                break;
            };
            self.bump();
            value = value * 16 + digit;
            digits += 1;
        }
        if digits == 0 {
            return self.bump().unwrap_or('\u{fffd}');
        }
        if self.rest().starts_with(css_space)
            && self.bump() == Some('\r')
            && self.rest().starts_with('\n')
        {
            self.bump();
        }
        char::from_u32(value)
            .filter(|&ch| ch != '\0')
            .unwrap_or('\u{fffd}')
    }
}

fn css_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

fn name_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || !ch.is_ascii()
}

fn valid_escape(text: &str) -> bool {
    text.starts_with('\\')
        && text[1..]
            .chars()
            .next()
            .is_some_and(|ch| !matches!(ch, '\n' | '\r' | '\x0c'))
}

fn starts_ident(text: &str) -> bool {
    let name = text.strip_prefix('-').unwrap_or(text);
    valid_escape(name)
        || name
            .chars()
            .next()
            .is_some_and(|ch| name_start(ch) || ch == '-')
}
