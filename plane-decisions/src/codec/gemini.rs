//! Gemini's native Decisions encoding; no networking, credentials or pricing.

use std::borrow::Cow;

use base64::Engine as _;
use serde::Deserialize;

use super::decisions::{
    self, fields, id, id_text, member, string, Kind, Output, Request, Result, MAX_CHOICES,
    MAX_LEVELS, MAX_QUESTIONS, MISSING,
};
use crate::{doc, spans};

const MEDIA_LIMIT: usize = 20 * 1024 * 1024;
const MAX_MODALITIES: usize = 16;
const MAX_MODALITY_NAME_BYTES: usize = 128;
const QUESTION_ID_PREFIX: u8 = b'q';
const CHOICE_ID_PREFIX: u8 = b'c';
pub(crate) const USAGE_TOTAL_TOKENS: &str = "total_tokens";
pub(crate) const USAGE_INPUT_TOKENS: &str = "total_input_tokens";
pub(crate) const USAGE_OUTPUT_TOKENS: &str = "total_output_tokens";

/// The one native model this dialect's requests are encoded for ([`encode`] refuses any other).
pub(crate) const MODEL: &str = "gemini-decision-1";

#[derive(Default)]
struct Media {
    images: usize,
    audio: usize,
    videos: usize,
    decoded: usize,
    parts: usize,
}

pub(crate) fn encode(
    request: &Request,
    body: &[u8],
    model: &str,
    bytes: &mut Vec<u8>,
) -> Result<()> {
    if model != MODEL {
        return Err("Gemini Decisions requires upstream model gemini-decision-1");
    }
    let mut out = Output::new(bytes, decisions::REQUEST_LIMIT);
    out.raw(b"{\"model\":");
    out.string(model);
    out.raw(b",\"input\":[");
    input(request, body, &mut out)?;
    out.raw(b"],\"questions\":{");
    for (at, question) in request.questions(body).enumerate() {
        if at != 0 {
            out.raw(b",");
        }
        out.string(id_text(&id(QUESTION_ID_PREFIX, at)));
        out.raw(b":{\"instructions\":");
        out.raw(question.instructions);
        match &question.kind {
            Kind::Predicate => out.raw(b",\"type\":\"noul\""),
            Kind::Choice(options) | Kind::Score(options) => {
                let score = matches!(&question.kind, Kind::Score(_));
                out.raw(if score {
                    b",\"type\":\"score\",\"criteria\":["
                } else {
                    b",\"type\":\"choice\",\"criteria\":{"
                });
                for (index, option) in options.iter().enumerate() {
                    let option = option?;
                    if index != 0 {
                        out.raw(b",");
                    }
                    if !score {
                        out.string(id_text(&id(CHOICE_ID_PREFIX, index)));
                        out.raw(b":");
                    }
                    out.quoted(|put| {
                        put(if score {
                            b"{\"label\":"
                        } else {
                            b"{\"value\":"
                        });
                        put(option.value);
                        if let Some(description) = option.description {
                            put(b",\"description\":");
                            put(description);
                        }
                        put(b"}");
                    });
                }
                out.raw(if score { b"]" } else { b"}" });
            }
        }
        out.raw(b"}");
    }
    out.raw(b"}}");
    out.finish()
}

fn input(request: &Request, body: &[u8], out: &mut Output<'_>) -> Result<()> {
    let mut media = Media::default();
    let (raw, audio, videos) = request.input(body);
    if raw.first() == Some(&b'"') {
        string(raw, true)?;
        text_part(raw, &mut media, out);
    } else {
        for message in doc::Elems::new(raw).ok_or("input must be text or user messages")? {
            let [kind, role, content] = fields(message, ["type", "role", "content"])?;
            if !doc::names(kind, "message") || !doc::names(role, "user") {
                return Err("Gemini compatibility accepts only user message input");
            }
            let content = content.ok_or(MISSING)?;
            if content.first() == Some(&b'"') {
                string(content, true)?;
                text_part(content, &mut media, out);
            } else {
                for part in
                    doc::Elems::new(content).ok_or("message content must be text or parts")?
                {
                    let kind = member(part, "type")?;
                    if doc::names(Some(kind), "input_text") {
                        let [_, text] = fields(part, ["type", "text"])?;
                        let text = text.ok_or(MISSING)?;
                        string(text, true)?;
                        text_part(text, &mut media, out);
                    } else if doc::names(Some(kind), "input_image") {
                        let [_, url] = fields(part, ["type", "image_url"])?;
                        media_part(url.ok_or(MISSING)?, "image", &mut media, out)?;
                    } else {
                        return Err("unsupported Gemini input content type");
                    }
                }
            }
        }
    }
    for (raw, kind) in [(audio, "audio"), (videos, "video")] {
        if let Some(raw) = raw.filter(|raw| *raw != b"null") {
            for clip in doc::Elems::new(raw).ok_or("media must be an array")? {
                media_part(clip, kind, &mut media, out)?;
            }
        }
    }
    if media.parts == 0 {
        return Err("input must not be empty");
    }
    Ok(())
}

fn separator(media: &mut Media, out: &mut Output<'_>) {
    if media.parts != 0 {
        out.raw(b",");
    }
    media.parts += 1;
}

fn text_part(raw: &[u8], media: &mut Media, out: &mut Output<'_>) {
    separator(media, out);
    out.raw(b"{\"type\":\"text\",\"text\":");
    out.raw(raw);
    out.raw(b"}");
}

/// A media string borrows its JSON contents when they have no escapes.
#[derive(Deserialize)]
#[serde(transparent)]
struct MediaText<'a>(#[serde(borrow)] Cow<'a, str>);

fn media_part(raw: &[u8], kind: &str, media: &mut Media, out: &mut Output<'_>) -> Result<()> {
    if raw.first() == Some(&b'"') {
        let MediaText(url) = sonic_rs::from_slice(raw).map_err(|_| "invalid media data URL")?;
        let (header, data) = url
            .strip_prefix("data:")
            .and_then(|value| value.split_once(','))
            .ok_or("remote media is unsupported; supply an inline base64 data URL")?;
        let mime = header
            .strip_suffix(";base64")
            .filter(|mime| !mime.contains(';'))
            .ok_or("invalid base64 media type")?;
        emit_media(kind, mime, data, media, out)
    } else {
        let [mime, data] = fields(raw, ["content_type", "base64"])?;
        let MediaText(mime) =
            sonic_rs::from_slice(mime.ok_or(MISSING)?).map_err(|_| "invalid media type")?;
        let MediaText(data) =
            sonic_rs::from_slice(data.ok_or(MISSING)?).map_err(|_| "invalid media base64")?;
        emit_media(kind, &mime, &data, media, out)
    }
}

fn emit_media(
    kind: &str,
    mime: &str,
    data: &str,
    media: &mut Media,
    out: &mut Output<'_>,
) -> Result<()> {
    let (count, cap, supported) = match kind {
        "image" => (
            &mut media.images,
            16,
            matches!(
                mime,
                "image/png"
                    | "image/jpeg"
                    | "image/webp"
                    | "image/heic"
                    | "image/heif"
                    | "image/gif"
                    | "image/bmp"
                    | "image/tiff"
            ),
        ),
        "audio" => (
            &mut media.audio,
            4,
            matches!(
                mime,
                "audio/wav"
                    | "audio/mp3"
                    | "audio/mpeg"
                    | "audio/aiff"
                    | "audio/aac"
                    | "audio/ogg"
                    | "audio/flac"
                    | "audio/m4a"
                    | "audio/opus"
                    | "audio/webm"
                    | "audio/l16"
                    | "audio/alaw"
                    | "audio/mulaw"
            ),
        ),
        "video" => (
            &mut media.videos,
            2,
            matches!(
                mime,
                "video/mp4"
                    | "video/mpeg"
                    | "video/mpg"
                    | "video/mov"
                    | "video/avi"
                    | "video/webm"
                    | "video/wmv"
                    | "video/x-flv"
                    | "video/3gpp"
            ),
        ),
        _ => return Err("unsupported media kind"),
    };
    if !supported || *count == cap {
        return Err("unsupported media MIME type or count limit");
    }
    *count += 1;
    if data.is_empty() || !data.len().is_multiple_of(4) {
        return Err("invalid media base64");
    }
    let mut scratch = [0u8; 768];
    let mut chunks = data.as_bytes().chunks(1024).peekable();
    while let Some(chunk) = chunks.next() {
        if chunks.peek().is_some() && chunk.contains(&b'=') {
            return Err("invalid media base64 padding");
        }
        let decoded = base64::engine::general_purpose::STANDARD
            .decode_slice(chunk, &mut scratch)
            .map_err(|_| "invalid media base64")?;
        media.decoded = media
            .decoded
            .checked_add(decoded)
            .filter(|count| *count <= MEDIA_LIMIT)
            .ok_or("decoded media exceeds 20 MiB")?;
    }
    separator(media, out);
    out.raw(b"{\"type\":");
    out.string(kind);
    out.raw(b",\"mime_type\":");
    out.string(mime);
    // The validated base64 alphabet contains no bytes that need JSON escaping.
    out.raw(b",\"data\":\"");
    out.raw(data.as_bytes());
    out.raw(b"\"}");
    Ok(())
}

/// A generated question/choice ID has a prefix and three digits. Score keys have one digit.
fn wire_index(raw: &[u8], prefix: Option<u8>) -> Option<usize> {
    if raw.first() != Some(&b'"') {
        return None;
    }
    let mut name = doc::Unescaped::of(raw);
    if prefix.is_some() && name.next() != prefix {
        return None;
    }
    let mut digit = || {
        name.next()
            .filter(u8::is_ascii_digit)
            .map(|b| usize::from(b - b'0'))
    };
    let index = if prefix.is_some() {
        digit()? * 100 + digit()? * 10 + digit()?
    } else {
        digit()?
    };
    name.next().is_none().then_some(index)
}

/// Index the generated keys of an object already checked for unique names; count unknown keys too.
fn indexed<const N: usize>(raw: &[u8], prefix: Option<u8>) -> Option<(usize, [Option<&[u8]>; N])> {
    let mut count = 0;
    let mut values = [None; N];
    spans::scan(raw, 0, |field| {
        count += 1;
        if let Some(slot) =
            wire_index(field.raw_key, prefix).and_then(|index| values.get_mut(index))
        {
            *slot = raw.get(field.value_start..field.value_end);
        }
    })?;
    Some((count, values))
}

pub(crate) fn normalize(
    request: &Request,
    body: &[u8],
    model: &str,
    reply: &[u8],
    bytes: &mut Vec<u8>,
) -> Result<()> {
    decisions::document(reply, decisions::REPLY_LIMIT)?;
    let [error, answers, usage] = doc::members(reply, ["error", "answers", "usage"]);
    if error.is_some_and(|value| value != b"null") {
        return Err("provider returned an error in a success response");
    }
    let [modalities, input, output, total] = usage.map_or([None; 4], |usage| {
        doc::members(
            usage,
            [
                "input_tokens_by_modality",
                USAGE_INPUT_TOKENS,
                USAGE_OUTPUT_TOKENS,
                USAGE_TOTAL_TOKENS,
            ],
        )
    });
    if let Some(modalities) = modalities {
        for (at, modality) in doc::Elems::new(modalities)
            .ok_or("invalid provider modality usage")?
            .enumerate()
        {
            if at == MAX_MODALITIES {
                return Err("provider modality usage exceeds metadata bound");
            }
            let [name, tokens] = fields(modality, ["modality", "tokens"])?;
            let name = name.ok_or(MISSING)?;
            string(name, true)?;
            if name.len() > MAX_MODALITY_NAME_BYTES || token(tokens.ok_or(MISSING)?).is_none() {
                return Err("invalid provider modality usage");
            }
        }
    }
    let answer_count_error = "provider answer count mismatch";
    let (count, answers) =
        indexed::<MAX_QUESTIONS>(answers.ok_or(MISSING)?, Some(QUESTION_ID_PREFIX))
            .ok_or(answer_count_error)?;
    if count != request.question_count() {
        return Err(answer_count_error);
    }
    let mut out = Output::new(bytes, decisions::REPLY_LIMIT);
    out.raw(b"{\"model\":");
    out.string(model);
    out.raw(b",\"answers\":[");
    for (at, question) in request.questions(body).enumerate() {
        if at != 0 {
            out.raw(b",");
        }
        let answer = answers[at].ok_or(MISSING)?;
        out.raw(b"{");
        if let Some(name) = question.name {
            out.raw(b"\"name\":");
            out.raw(name);
            out.raw(b",");
        }
        match &question.kind {
            Kind::Predicate => {
                if !doc::names(doc::member(answer, "type"), "noul") {
                    return Err("provider answer type mismatch");
                }
                let value = member(answer, "noul")?;
                if !(0.01..=0.99).contains(&probability(value)?) {
                    return Err("invalid noul probability");
                }
                probability(member(answer, "confidence")?)?;
                out.raw(b"\"type\":\"predicate\",\"probability\":");
                out.raw(value);
            }
            Kind::Choice(options) | Kind::Score(options) => {
                let score = matches!(&question.kind, Kind::Score(_));
                let expected = if score { "score" } else { "choice" };
                if !doc::names(doc::member(answer, "type"), expected) {
                    return Err("provider answer type mismatch");
                }
                let confidence = member(answer, "confidence")?;
                probability(confidence)?;
                let option_count_error = "provider option count mismatch";
                let prefix = (!score).then_some(CHOICE_ID_PREFIX);
                let (count, probabilities) =
                    indexed::<MAX_CHOICES>(member(answer, "probabilities")?, prefix)
                        .ok_or(option_count_error)?;
                if count != options.len() {
                    return Err(option_count_error);
                }
                out.raw(b"\"type\":");
                out.string(expected);
                let mut selected = None;
                if score {
                    let value = member(answer, "score")?;
                    let number = sonic_rs::from_slice::<f64>(value).map_err(|_| "invalid score")?;
                    if !number.is_finite() || !(0.0..=(options.len() - 1) as f64).contains(&number)
                    {
                        return Err("score outside rubric");
                    }
                    let legend_error = "provider legend mismatch";
                    let (count, legend) = indexed::<MAX_LEVELS>(member(answer, "legend")?, None)
                        .ok_or(legend_error)?;
                    if count != options.len() {
                        return Err(legend_error);
                    }
                    for label in &legend[..options.len()] {
                        string(label.ok_or(MISSING)?, true)?;
                    }
                    out.raw(b",\"score\":");
                    out.raw(value);
                } else {
                    let chosen = member(answer, "choice")?;
                    let index = wire_index(chosen, prefix).ok_or("unknown provider choice")?;
                    let picked = options
                        .iter()
                        .nth(index)
                        .ok_or("unknown provider choice")??;
                    selected = Some(index);
                    out.raw(b",\"choice\":");
                    out.raw(picked.value);
                }
                out.raw(b",\"confidence\":");
                out.raw(confidence);
                out.raw(b",\"probabilities\":[");
                let mut selected_probability = 0.0_f64;
                let mut highest_probability = 0.0_f64;
                for (index, option) in options.iter().enumerate() {
                    let option = option?;
                    if index != 0 {
                        out.raw(b",");
                    }
                    let value = probabilities[index].ok_or(MISSING)?;
                    let number = probability(value)?;
                    if selected.is_some() {
                        highest_probability = highest_probability.max(number);
                        if selected == Some(index) {
                            selected_probability = number;
                        }
                    }
                    out.raw(b"{\"value\":");
                    if score {
                        out.raw(&[b'0' + index as u8]);
                        out.raw(b",\"label\":");
                    }
                    out.raw(option.value);
                    out.raw(b",\"probability\":");
                    out.raw(value);
                    out.raw(b"}");
                }
                if selected.is_some() && selected_probability < highest_probability {
                    return Err("provider choice contradicts probabilities");
                }
                out.raw(b"]");
            }
        }
        out.raw(b"}");
    }
    out.raw(b"]");
    if usage.is_some() {
        let input_tokens = input.and_then(token);
        let output_tokens = output.and_then(token);
        let total_tokens = total.and_then(token);
        out.raw(b",\"usage\":{");
        let mut first = true;
        for (value, public) in [
            (input.filter(|_| input_tokens.is_some()), "input_tokens"),
            (output.filter(|_| output_tokens == Some(0)), "output_tokens"),
            (
                total.filter(|_| {
                    total_tokens.is_some()
                        && output_tokens == Some(0)
                        && total_tokens == input_tokens
                }),
                USAGE_TOTAL_TOKENS,
            ),
        ] {
            if let Some(value) = value {
                if !first {
                    out.raw(b",");
                }
                first = false;
                out.string(public);
                out.raw(b":");
                out.raw(value);
            }
        }
        out.raw(b"}");
    }
    out.raw(b"}");
    out.finish()
}

fn probability(raw: &[u8]) -> Result<f64> {
    sonic_rs::from_slice::<f64>(raw)
        .ok()
        .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
        .ok_or("invalid provider probability")
}

pub(crate) fn token(raw: &[u8]) -> Option<u64> {
    sonic_rs::from_slice::<u64>(raw).ok()
}
