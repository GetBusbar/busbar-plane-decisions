//! Bounded correspondence between array and keyed decision questions.
//! JSON syntax, escaping and spans use the plane's existing codec seam.

use crate::{doc, driven, spans};

pub(crate) const REQUEST_LIMIT: usize = 32 * 1024 * 1024;
pub(crate) const REPLY_LIMIT: usize = 4 * 1024 * 1024;
pub(crate) type Result<T> = core::result::Result<T, &'static str>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    Array,
    Keyed,
}

pub(crate) struct Question<'a> {
    pub(crate) name: Option<&'a [u8]>,
    pub(crate) instructions: &'a [u8],
    pub(crate) kind: Kind<'a>,
}

pub(crate) enum Kind<'a> {
    Predicate(Option<&'a [u8]>),
    Choice(Vec<OptionText<'a>>),
    Score(Vec<OptionText<'a>>),
}

pub(crate) struct OptionText<'a> {
    pub(crate) value: &'a [u8],
    pub(crate) description: Option<&'a [u8]>,
}

pub(crate) struct Request<'a> {
    pub(crate) body: &'a [u8],
    pub(crate) shape: Shape,
    pub(crate) questions: Vec<Question<'a>>,
}

/// One bounded output buffer. Escaping also goes through the checked append.
pub(crate) struct Output<'a> {
    bytes: &'a mut Vec<u8>,
    limit: usize,
    overflow: bool,
}

impl<'a> Output<'a> {
    pub(crate) fn new(bytes: &'a mut Vec<u8>, limit: usize) -> Self {
        bytes.clear();
        Self {
            bytes,
            limit,
            overflow: false,
        }
    }

    pub(crate) fn raw(&mut self, bytes: &[u8]) {
        if self.overflow || bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            self.overflow = true;
        } else {
            self.bytes.extend_from_slice(bytes);
        }
    }

    pub(crate) fn string(&mut self, text: &str) {
        doc::put_string(text, &mut |piece| self.raw(piece));
    }

    pub(crate) fn quoted(&mut self, mut write: impl FnMut(&mut dyn FnMut(&[u8]))) {
        self.raw(b"\"");
        write(&mut |piece| doc::put_escaped(piece, &mut |escaped| self.raw(escaped)));
        self.raw(b"\"");
    }

    pub(crate) fn finish(self) -> Result<()> {
        if self.overflow {
            self.bytes.clear();
            Err("decision document exceeds byte limit")
        } else {
            Ok(())
        }
    }
}

pub(crate) fn document(bytes: &[u8], limit: usize) -> Result<()> {
    if bytes.len() > limit || spans::exceeds_max_depth(bytes, 100) {
        return Err("decision document exceeds byte or depth limit");
    }
    if !driven::valid(bytes) || !driven::unique_names(bytes) {
        return Err("invalid decision JSON or duplicate object member");
    }
    Ok(())
}

pub(crate) fn fields(object: &[u8], allowed: &[&str]) -> Result<()> {
    let mut known = true;
    let scanned = spans::scan(object, 0, |field| {
        known &= allowed.iter().any(|name| field.is(name));
    });
    if scanned.is_none() || !known {
        return Err("unsupported decision field or object shape");
    }
    Ok(())
}

pub(crate) fn member<'a>(object: &'a [u8], name: &str) -> Result<&'a [u8]> {
    doc::member(object, name).ok_or("missing required decision field")
}

pub(crate) fn string(raw: &[u8], nonempty: bool) -> Result<()> {
    if raw.first() != Some(&b'"') || (nonempty && doc::Unescaped::of(raw).next().is_none()) {
        return Err("decision field must be a string");
    }
    Ok(())
}

pub(crate) fn id(prefix: u8, at: usize) -> [u8; 4] {
    [
        prefix,
        b'0' + (at / 100) as u8,
        b'0' + ((at / 10) % 10) as u8,
        b'0' + (at % 10) as u8,
    ]
}

pub(crate) fn id_text(id: &[u8; 4]) -> &str {
    core::str::from_utf8(id).unwrap_or("")
}

impl<'a> Request<'a> {
    pub(crate) fn parse(body: &'a [u8], shape: Shape) -> Result<Self> {
        document(body, REQUEST_LIMIT)?;
        let input = match shape {
            Shape::Array => "input",
            Shape::Keyed => "state",
        };
        fields(
            body,
            &["model", input, "questions", "images", "audio", "videos"],
        )?;
        if shape == Shape::Array && doc::member(body, "images").is_some() {
            return Err("array input uses ordered input_image parts");
        }
        string(member(body, "model")?, true)?;
        member(body, input)?;
        let raw = member(body, "questions")?;
        let mut questions = Vec::new();
        match shape {
            Shape::Array => {
                for question in doc::Elems::new(raw).ok_or("questions must be an array")? {
                    if questions.len() == 128 {
                        return Err("Gemini compatibility accepts at most 128 questions");
                    }
                    questions.push(parse_question(question, None, shape)?);
                }
            }
            Shape::Keyed => {
                let mut failure = None;
                spans::scan(raw, 0, |field| {
                    if failure.is_some() {
                        return;
                    }
                    if questions.len() == 128 {
                        failure = Some("Gemini compatibility accepts at most 128 questions");
                        return;
                    }
                    match parse_question(
                        &raw[field.value_start..field.value_end],
                        Some(field.raw_key),
                        shape,
                    ) {
                        Ok(question) => questions.push(question),
                        Err(why) => failure = Some(why),
                    }
                })
                .ok_or("questions must be a keyed object")?;
                if let Some(why) = failure {
                    return Err(why);
                }
            }
        }
        if questions.is_empty() {
            return Err("questions must not be empty");
        }
        Ok(Self {
            body,
            shape,
            questions,
        })
    }
}

fn parse_question<'a>(raw: &'a [u8], key: Option<&'a [u8]>, shape: Shape) -> Result<Question<'a>> {
    let kind = member(raw, "type")?;
    let instructions = member(raw, "instructions")?;
    string(instructions, true)?;
    let name = if shape == Shape::Array {
        doc::member(raw, "name")
    } else {
        key
    };
    if let Some(name) = name {
        string(name, false)?;
    }
    let allowed_kind = if shape == Shape::Array {
        "predicate"
    } else {
        "noul"
    };
    let kind = if doc::names(Some(kind), allowed_kind) {
        if shape == Shape::Array {
            fields(raw, &["type", "name", "instructions"])?;
        } else {
            fields(raw, &["type", "instructions", "criteria"])?;
        }
        let criteria = doc::member(raw, "criteria");
        if let Some(criteria) = criteria {
            fields(criteria, &["true", "false"])?;
            for field in ["true", "false"] {
                if let Some(value) = doc::member(criteria, field) {
                    string(value, false)?;
                }
            }
        }
        Kind::Predicate(criteria)
    } else if doc::names(Some(kind), "choice") {
        let options = if shape == Shape::Array {
            fields(raw, &["type", "name", "instructions", "choices"])?;
            array_options(member(raw, "choices")?, false)?
        } else {
            fields(raw, &["type", "instructions", "criteria"])?;
            map_options(member(raw, "criteria")?)?
        };
        if options.len() < 2 {
            return Err("choice requires 2 to 255 options");
        }
        Kind::Choice(options)
    } else if doc::names(Some(kind), "score") {
        let options = if shape == Shape::Array {
            fields(raw, &["type", "name", "instructions", "levels"])?;
            array_options(member(raw, "levels")?, true)?
        } else {
            fields(raw, &["type", "instructions", "criteria"])?;
            let mut options = Vec::new();
            for value in doc::Elems::new(member(raw, "criteria")?)
                .ok_or("score criteria must be an array")?
            {
                if options.len() == 10 {
                    return Err("score accepts 2 to 10 levels");
                }
                string(value, true)?;
                options.push(OptionText {
                    value,
                    description: None,
                });
            }
            options
        };
        if !(2..=10).contains(&options.len()) {
            return Err("score accepts 2 to 10 levels");
        }
        Kind::Score(options)
    } else {
        return Err("unsupported Gemini question type");
    };
    Ok(Question {
        name,
        instructions,
        kind,
    })
}

fn array_options(raw: &[u8], score: bool) -> Result<Vec<OptionText<'_>>> {
    let mut options: Vec<OptionText<'_>> = Vec::new();
    for option in doc::Elems::new(raw).ok_or("options must be an array")? {
        if options.len() == if score { 10 } else { 255 } {
            return Err("too many decision options");
        }
        let field = if score { "label" } else { "value" };
        fields(option, &[field, "description"])?;
        let value = member(option, field)?;
        if score || !matches!(value, b"true" | b"false") {
            string(value, score)?;
        }
        if !score && options.iter().any(|prior| doc::same(prior.value, value)) {
            return Err("duplicate typed choice value");
        }
        let description = doc::member(option, "description");
        if let Some(description) = description {
            string(description, false)?;
        }
        options.push(OptionText { value, description });
    }
    Ok(options)
}

fn map_options(raw: &[u8]) -> Result<Vec<OptionText<'_>>> {
    let mut options = Vec::new();
    let mut failure = None;
    spans::scan(raw, 0, |field| {
        if failure.is_some() {
            return;
        }
        if options.len() == 255 {
            failure = Some("too many choice options");
            return;
        }
        let value = &raw[field.value_start..field.value_end];
        if string(field.raw_key, true).is_err() || string(value, false).is_err() {
            failure = Some("choice labels and descriptions must be strings");
        } else {
            options.push(OptionText {
                value: field.raw_key,
                description: Some(value),
            });
        }
    })
    .ok_or("choice criteria must be an object")?;
    if let Some(why) = failure {
        return Err(why);
    }
    Ok(options)
}
