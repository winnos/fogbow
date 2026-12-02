use super::quality_edit::{ComputedEdit, EditVersion};
use super::{
    documents::{Document, DocumentEdit, DocumentId},
    line_input::LineInput,
};
use std::{ops::Range, time::Duration};
use tempest_syntax::color::{Rgba, parse, write};
use tempest_text::{Buffer, Change, EditKind, SelectionSet, UndoGroupToken};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Hsva {
    pub(crate) hue: f64,
    pub(crate) saturation: f64,
    pub(crate) value: f64,
    pub(crate) alpha: f64,
}

impl From<Rgba> for Hsva {
    fn from(rgba: Rgba) -> Self {
        let Rgba {
            red,
            green,
            blue,
            alpha,
        } = rgba;
        let value = red.max(green).max(blue);
        let delta = value - red.min(green).min(blue);
        let hue = if delta == 0. {
            0.
        } else if value == red {
            (green - blue) / delta
        } else if value == green {
            (blue - red) / delta + 2.
        } else {
            (red - green) / delta + 4.
        };
        Self {
            hue: hue.rem_euclid(6.) / 6.,
            saturation: if value == 0. { 0. } else { delta / value },
            value,
            alpha,
        }
    }
}

impl From<Hsva> for Rgba {
    fn from(hsv: Hsva) -> Self {
        let channel = |offset: f64| {
            let sector = (offset + hsv.hue * 6.).rem_euclid(6.);
            hsv.value * (1. - hsv.saturation * sector.min(4. - sector).clamp(0., 1.))
        };
        Self {
            red: channel(5.),
            green: channel(3.),
            blue: channel(1.),
            alpha: hsv.alpha,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Control {
    SaturationValue,
    Hue,
    Alpha,
    Literal,
}

#[derive(Clone, Copy)]
pub(crate) enum Key {
    Enter,
    Escape,
    Tab { backwards: bool },
    Arrow { x: i8, y: i8 },
    Other,
}

pub(crate) enum KeyEffect {
    Commit,
    Cancel,
    CommitMark,
    ClearMark,
    Field,
    Consume,
    Move(Control, f64, f64),
}

pub(crate) struct Session {
    pub(crate) document: DocumentId,
    pub(crate) range: Range<usize>,
    pub(crate) input: LineInput,
    pub(crate) color: Hsva,
    pub(crate) control: Control,
    pub(crate) invalid: bool,
    version: u64,
    original: String,
    original_color: Rgba,
    current: String,
    field_revision: u64,
    group: Option<UndoGroupToken>,
}

impl Session {
    pub(crate) fn open(doc: &Document, range: Range<usize>) -> Option<Self> {
        if doc.read_only_reason.is_some() || doc.view.is_some() {
            return None;
        }
        let original = doc.buffer.as_ref()?.slice(range.clone()).ok()?.to_string();
        let original_color = parse(&original)?;
        Some(Self {
            document: doc.id,
            range,
            input: Self::field(&original),
            color: original_color.into(),
            control: Control::SaturationValue,
            invalid: false,
            version: doc.version,
            current: original.clone(),
            original,
            original_color,
            field_revision: 0,
            group: None,
        })
    }

    fn field(text: &str) -> LineInput {
        let text = text.replace(['\r', '\n'], " ");
        LineInput {
            buffer: Buffer::new(&text),
            selections: SelectionSet::caret(text.len()),
            ..LineInput::default()
        }
    }

    pub(crate) fn matches(&self, doc: &Document) -> bool {
        self.document == doc.id && self.version == doc.version && doc.read_only_reason.is_none()
    }

    pub(crate) fn sync_field(&mut self, doc: &mut Document) {
        if self.input.revision == self.field_revision || self.input.composition().is_some() {
            return;
        }
        self.field_revision = self.input.revision;
        match parse(&self.input.buffer.serialize()) {
            Some(rgba) => {
                self.invalid = false;
                self.color = rgba.into();
                self.apply(doc, rgba);
            }
            None => self.invalid = true,
        }
    }

    pub(crate) fn set(&mut self, doc: &mut Document, control: Control, x: f64, y: f64) {
        let previous = self.color;
        match control {
            Control::SaturationValue => {
                self.color.saturation = x.clamp(0., 1.);
                self.color.value = 1. - y.clamp(0., 1.);
            }
            Control::Hue => self.color.hue = x.clamp(0., 1.),
            Control::Alpha => self.color.alpha = x.clamp(0., 1.),
            Control::Literal => return,
        }
        if self.color != previous {
            let rgba = if self.color == self.original_color.into() {
                self.original_color
            } else if control == Control::Alpha {
                // An opacity change need not round-trip the other channels.
                Rgba {
                    alpha: self.color.alpha,
                    ..parse(&self.current).unwrap()
                }
            } else {
                self.color.into()
            };
            self.apply(doc, rgba);
        }
        if self.invalid || self.input.buffer.serialize() != self.current {
            self.input = Self::field(&self.current);
            self.field_revision = self.input.revision;
            self.invalid = false;
        }
    }

    fn apply(&mut self, doc: &mut Document, rgba: Rgba) {
        if !self.matches(doc) {
            return;
        }
        let replacement = write(&self.original, rgba).expect("validated picker literal");
        if replacement == self.current {
            return;
        }
        let tx = ComputedEdit::new(
            EditVersion {
                document: doc.version,
                composition: 0,
            },
            vec![Change::new(self.range.clone(), replacement.as_str())],
        )
        .transaction(doc.selections.clone());
        if doc
            .apply(
                DocumentEdit::Joined(&tx, &mut self.group, None),
                EditKind::Isolated,
                Duration::ZERO,
            )
            .is_ok()
        {
            self.range.end = self.range.start + replacement.len();
            self.current = replacement;
            self.version = doc.version;
        }
    }

    pub(crate) fn finish(self, doc: &mut Document, cancel: bool) {
        if (cancel || self.current == self.original)
            && self.matches(doc)
            && let Some(group) = self.group
        {
            let _ = doc.apply(
                DocumentEdit::CancelJoined(group),
                EditKind::Isolated,
                Duration::ZERO,
            );
        }
    }

    pub(crate) fn key(&mut self, key: Key) -> KeyEffect {
        let marked = self.input.composition().is_some();
        match key {
            Key::Enter | Key::Tab { .. } if marked => KeyEffect::CommitMark,
            Key::Escape if marked => KeyEffect::ClearMark,
            Key::Enter if self.invalid => KeyEffect::Consume,
            Key::Enter => KeyEffect::Commit,
            Key::Escape => KeyEffect::Cancel,
            Key::Tab { backwards } => {
                let stops = [
                    Control::SaturationValue,
                    Control::Hue,
                    Control::Alpha,
                    Control::Literal,
                ];
                let index = stops.iter().position(|stop| *stop == self.control).unwrap();
                self.control =
                    stops[(index + if backwards { stops.len() - 1 } else { 1 }) % stops.len()];
                KeyEffect::Consume
            }
            Key::Arrow { .. } if marked => KeyEffect::Consume,
            Key::Arrow { x, y } if self.control != Control::Literal => {
                const STEP: f64 = 0.01;
                let delta = f64::from(x - y) * STEP;
                let (x, y) = match self.control {
                    Control::SaturationValue => (
                        self.color.saturation + f64::from(x) * STEP,
                        1. - self.color.value + f64::from(y) * STEP,
                    ),
                    Control::Hue => (self.color.hue + delta, 0.),
                    Control::Alpha => (self.color.alpha + delta, 0.),
                    Control::Literal => unreachable!(),
                };
                KeyEffect::Move(self.control, x, y)
            }
            _ if self.control == Control::Literal => KeyEffect::Field,
            _ => KeyEffect::Consume,
        }
    }
}
