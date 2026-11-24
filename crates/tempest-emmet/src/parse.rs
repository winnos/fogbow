use crate::{EmmetError, ErrorKind};

pub(crate) struct Node<'a> {
    pub(crate) kind: Kind<'a>,
    pub(crate) children: Vec<usize>,
    pub(crate) count: Option<usize>,
    pub(crate) offset: usize,
    parent: usize,
}

pub(crate) enum Kind<'a> {
    Group,
    Text(&'a str),
    Element(Element<'a>),
}

#[derive(Default)]
pub(crate) struct Element<'a> {
    pub(crate) name: &'a str,
    pub(crate) id: Option<&'a str>,
    pub(crate) classes: Vec<&'a str>,
    pub(crate) attributes: Vec<(&'a str, &'a str)>,
}

struct Scope {
    group: usize,
    parent: usize,
    last: Option<usize>,
    separator: Option<(char, usize)>,
}

impl Scope {
    fn new(group: usize) -> Self {
        Self {
            group,
            parent: group,
            last: None,
            separator: None,
        }
    }
}

struct Parser<'a> {
    input: &'a str,
    offset: usize,
    nodes: Vec<Node<'a>>,
}

pub(crate) fn parse(input: &str) -> Result<Vec<Node<'_>>, EmmetError> {
    let mut parser = Parser {
        input,
        offset: 0,
        nodes: Vec::new(),
    };
    parser.add(0, 0, Kind::Group);
    parser.parse()
}

impl<'a> Parser<'a> {
    fn parse(mut self) -> Result<Vec<Node<'a>>, EmmetError> {
        let mut scopes = vec![Scope::new(0)];
        while let Some(scope) = scopes.last_mut() {
            let offset = self.offset;
            let character = self.peek();
            if character.is_none() || character == Some(')') && scope.group != 0 {
                if let Some((operator, offset)) = scope.separator {
                    return Err(unexpected(operator, offset));
                }
                if scope.group == 0 {
                    return Ok(self.nodes);
                }
                let Some(')') = character else {
                    return Err(EmmetError {
                        kind: ErrorKind::UnclosedGroup,
                        offset: self.nodes[scope.group].offset,
                    });
                };
                if scope.last.is_none() {
                    return Err(unexpected(')', offset));
                }
                let group = scope.group;
                self.bump();
                self.nodes[group].count = self.multiplier()?;
                scopes.pop();
                continue;
            }
            let character = character.expect("end of input handled above");

            if let Some(last) = scope.last
                && scope.separator.is_none()
            {
                match character {
                    '>' => scope.parent = self.child_parent(last, offset)?,
                    '+' => {}
                    '^' => {
                        while self.peek() == Some('^') {
                            self.bump();
                            if scope.parent != scope.group {
                                scope.parent = self.nodes[scope.parent].parent;
                                while scope.parent != scope.group
                                    && matches!(self.nodes[scope.parent].kind, Kind::Group)
                                {
                                    scope.parent = self.nodes[scope.parent].parent;
                                }
                            }
                        }
                        scope.separator = Some(('^', self.offset - 1));
                        continue;
                    }
                    _ => return Err(unexpected(character, offset)),
                }
                self.bump();
                scope.separator = Some((character, offset));
                continue;
            }

            scope.separator = None;
            let parent = scope.parent;
            let node = match character {
                '(' => {
                    self.bump();
                    let group = self.add(parent, offset, Kind::Group);
                    scope.last = Some(group);
                    scopes.push(Scope::new(group));
                    continue;
                }
                '{' => {
                    let text = self.text()?;
                    self.add(parent, offset, Kind::Text(text))
                }
                _ => self.element(parent)?,
            };
            self.nodes[node].count = self.multiplier()?;
            scope.last = Some(node);
        }
        unreachable!("the root scope remains active until parsing ends")
    }

    fn child_parent(&self, mut node: usize, offset: usize) -> Result<usize, EmmetError> {
        loop {
            match self.nodes[node].kind {
                Kind::Element(_) => return Ok(node),
                Kind::Text(_) => return Err(unexpected('>', offset)),
                // The child attaches to the last root of the group, inside each repetition.
                Kind::Group => node = *self.nodes[node].children.last().expect("nonempty group"),
            }
        }
    }

    fn add(&mut self, parent: usize, offset: usize, kind: Kind<'a>) -> usize {
        let index = self.nodes.len();
        self.nodes.push(Node {
            kind,
            children: Vec::new(),
            count: None,
            offset,
            parent,
        });
        if index != 0 {
            self.nodes[parent].children.push(index);
        }
        index
    }

    fn element(&mut self, parent: usize) -> Result<usize, EmmetError> {
        let offset = self.offset;
        let name = self.word();
        // Numbering contributes digits, so an explicit name must start with a literal letter.
        if let Some(first) = name.chars().next()
            && !first.is_alphabetic()
        {
            return Err(unexpected(first, offset));
        }
        let mut element = Element {
            name,
            ..Element::default()
        };
        while let Some(character) = self.peek() {
            match character {
                '#' | '.' => {
                    let marker = self.offset;
                    self.bump();
                    let value = self.word();
                    if value.is_empty() {
                        return Err(unexpected(character, marker));
                    }
                    if character == '#' {
                        element.id = Some(value);
                    } else {
                        element.classes.push(value);
                    }
                }
                '[' => self.attributes(&mut element.attributes)?,
                _ => break,
            }
        }
        if self.offset == offset {
            return Err(unexpected(
                self.peek().expect("element begins at a character"),
                offset,
            ));
        }
        let node = self.add(parent, offset, Kind::Element(element));
        while self.peek() == Some('{') {
            let offset = self.offset;
            let text = self.text()?;
            self.add(node, offset, Kind::Text(text));
        }
        Ok(node)
    }

    fn multiplier(&mut self) -> Result<Option<usize>, EmmetError> {
        if self.peek() != Some('*') {
            return Ok(None);
        }
        let offset = self.offset;
        self.bump();
        let digits = self.take_while(|c| c.is_ascii_digit());
        match digits.parse() {
            Ok(count) if count > 0 => Ok(Some(count)),
            _ => Err(EmmetError {
                kind: ErrorKind::InvalidMultiplier,
                offset,
            }),
        }
    }

    fn word(&mut self) -> &'a str {
        let start = self.offset;
        loop {
            self.take_while(name_character);
            if self.peek() != Some('$') {
                return &self.input[start..self.offset];
            }
            let (_, _, rest) = numbering(&self.input[self.offset..]);
            self.offset = self.input.len() - rest.len();
        }
    }

    fn attributes(&mut self, attributes: &mut Vec<(&'a str, &'a str)>) -> Result<(), EmmetError> {
        let error = EmmetError {
            kind: ErrorKind::UnclosedAttributes,
            offset: self.offset,
        };
        self.bump();
        loop {
            self.take_while(char::is_whitespace);
            let character = self.peek().ok_or_else(|| error.clone())?;
            if character == ']' {
                self.bump();
                return Ok(());
            }
            let name_offset = self.offset;
            let name = self.take_while(name_character);
            if name.is_empty() {
                return Err(unexpected(character, name_offset));
            }
            self.take_while(char::is_whitespace);
            let value = if self.peek() == Some('=') {
                self.bump();
                self.take_while(char::is_whitespace);
                let character = self.peek().ok_or_else(|| error.clone())?;
                if matches!(character, '"' | '\'') {
                    self.bump();
                    let value = self.delimited(character).ok_or_else(|| error.clone())?;
                    if let Some(next) = self.peek()
                        && next != ']'
                        && !next.is_whitespace()
                    {
                        return Err(unexpected(next, self.offset));
                    }
                    value
                } else {
                    self.take_while(|c| c != ']' && !c.is_whitespace())
                }
            } else {
                ""
            };
            attributes.push((name, value));
        }
    }

    fn text(&mut self) -> Result<&'a str, EmmetError> {
        let offset = self.offset;
        self.bump();
        self.delimited('}').ok_or(EmmetError {
            kind: ErrorKind::UnclosedText,
            offset,
        })
    }

    fn delimited(&mut self, closing: char) -> Option<&'a str> {
        let start = self.offset;
        let mut braces = 0;
        while let Some(character) = self.peek() {
            let end = self.offset;
            self.bump();
            if character == '\\' {
                self.bump();
            } else if character == closing {
                if braces == 0 {
                    return Some(&self.input[start..end]);
                }
                braces -= 1;
            } else if closing == '}' && character == '{' {
                braces += 1;
            }
        }
        None
    }

    fn peek(&self) -> Option<char> {
        self.input[self.offset..].chars().next()
    }

    fn bump(&mut self) {
        if let Some(character) = self.peek() {
            self.offset += character.len_utf8();
        }
    }

    fn take_while(&mut self, predicate: impl Fn(char) -> bool) -> &'a str {
        let start = self.offset;
        while self.peek().is_some_and(&predicate) {
            self.bump();
        }
        &self.input[start..self.offset]
    }
}

fn name_character(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '-' | '_' | ':')
}

pub(crate) fn numbering(input: &str) -> (usize, Option<(bool, &str)>, &str) {
    let rest = input.trim_start_matches('$');
    let width = input.len() - rest.len();
    if let Some(modifier) = rest.strip_prefix('@') {
        let reverse = modifier.starts_with('-');
        let digits = modifier.strip_prefix('-').unwrap_or(modifier);
        let end = digits
            .as_bytes()
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        (width, Some((reverse, &digits[..end])), &digits[end..])
    } else {
        (width, None, rest)
    }
}

pub(crate) fn unexpected(character: char, offset: usize) -> EmmetError {
    EmmetError {
        kind: ErrorKind::UnexpectedCharacter(character),
        offset,
    }
}
