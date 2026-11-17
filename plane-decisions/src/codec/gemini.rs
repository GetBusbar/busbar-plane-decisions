//! Gemini's native Decisions encoding; no networking, credentials or pricing.

use base64::Engine as _;

use super::decisions::{
    self, fields, id, id_text, member, string, Kind, Output, Request, Result, Shape,
};
use crate::doc;

const MEDIA_LIMIT: usize = 20 * 1024 * 1024;

#[derive(Default)]
struct Media {
    images: usize,
    audio: usize,
    videos: usize,
    decoded: usize,
    parts: usize,
}

pub(crate) fn encode(request: &Request<'_>, model: &str, bytes: &mut Vec<u8>) -> Result<()> {
    if model != "gemini-decision-1" {
        return Err("Gemini Decisions requires upstream model gemini-decision-1");
    }
    let mut out = Output::new(bytes, decisions::REQUEST_LIMIT);
    out.raw(b"{\"model\":");
    out.string(model);
    out.raw(b",\"input\":[");
    input(request, &mut out)?;
    out.raw(b"],\"questions\":{");
    for (at, question) in request.questions.iter().enumerate() {
        if at != 0 {
            out.raw(b",");
        }
        out.string(id_text(&id(b'q', at)));
        out.raw(b":{\"instructions\":");
        out.raw(question.instructions);
        match &question.kind {
            Kind::Predicate(criteria) => {
                out.raw(b",\"type\":\"noul\"");
                if let Some(criteria) = criteria {
                    out.raw(b",\"criteria\":{");
                    let mut first = true;
                    for (from, to) in [("true", "true_description"), ("false", "false_description")]
                    {
                        if let Some(value) = doc::member(criteria, from) {
                            if !first {
                                out.raw(b",");
                            }
                            first = false;
                            out.string(to);
                            out.raw(b":");
                            out.raw(value);
                        }
                    }
                    out.raw(b"}");
                }
            }
            Kind::Choice(options) | Kind::Score(options) => {
                let score = matches!(&question.kind, Kind::Score(_));
                out.raw(if score {
                    b",\"type\":\"score\",\"criteria\":["
                } else {
                    b",\"type\":\"choice\",\"criteria\":{"
                });
                for (index, option) in options.iter().enumerate() {
                    if index != 0 {
                        out.raw(b",");
                    }
                    if !score {
                        out.string(id_text(&id(b'c', index)));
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

fn input(request: &Request<'_>, out: &mut Output<'_>) -> Result<()> {
    let mut media = Media::default();
    let raw = member(
        request.body,
        if request.shape == Shape::Array {
            "input"
        } else {
            "state"
        },
    )?;
    if raw.first() == Some(&b'"') {
        string(raw, true)?;
        text_part(raw, &mut media, out);
    } else if request.shape == Shape::Keyed {
        if !matches!(raw.first(), Some(b'{' | b'[')) {
            return Err("state must be text, object or array");
        }
        separator(&mut media, out);
        out.raw(b"{\"type\":\"text\",\"text\":");
        out.quoted(|put| put(raw));
        out.raw(b"}");
    } else {
        for message in doc::Elems::new(raw).ok_or("input must be text or user messages")? {
            fields(message, &["type", "role", "content"])?;
            if !doc::names(doc::member(message, "type"), "message")
                || !doc::names(doc::member(message, "role"), "user")
            {
                return Err("Gemini compatibility accepts only user message input");
            }
            let content = member(message, "content")?;
            if content.first() == Some(&b'"') {
                string(content, true)?;
                text_part(content, &mut media, out);
            } else {
                for part in
                    doc::Elems::new(content).ok_or("message content must be text or parts")?
                {
                    let kind = member(part, "type")?;
                    if doc::names(Some(kind), "input_text") {
                        fields(part, &["type", "text"])?;
                        let text = member(part, "text")?;
                        string(text, true)?;
                        text_part(text, &mut media, out);
                    } else if doc::names(Some(kind), "input_image") {
                        fields(part, &["type", "image_url"])?;
                        media_part(member(part, "image_url")?, "image", &mut media, out)?;
                    } else {
                        return Err("unsupported Gemini input content type");
                    }
                }
            }
        }
    }
    for (field, kind) in [("images", "image"), ("audio", "audio"), ("videos", "video")] {
        if let Some(raw) = doc::member(request.body, field).filter(|raw| *raw != b"null") {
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

fn media_part(raw: &[u8], kind: &str, media: &mut Media, out: &mut Output<'_>) -> Result<()> {
    let (data, mime);
    let url;
    if raw.first() == Some(&b'"') {
        url = sonic_rs::from_slice::<String>(raw).map_err(|_| "invalid media data URL")?;
        let (header, bytes) = url
            .strip_prefix("data:")
            .and_then(|value| value.split_once(','))
            .ok_or("remote media is unsupported; supply an inline base64 data URL")?;
        mime = header
            .strip_suffix(";base64")
            .filter(|mime| !mime.contains(';'))
            .ok_or("invalid base64 media type")?;
        data = bytes;
        emit_media(kind, mime, data, media, out)
    } else {
        fields(raw, &["content_type", "base64"])?;
        let mime = sonic_rs::from_slice::<String>(member(raw, "content_type")?)
            .map_err(|_| "invalid media type")?;
        let data = sonic_rs::from_slice::<String>(member(raw, "base64")?)
            .map_err(|_| "invalid media base64")?;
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
    if data.is_empty() || data.len() % 4 != 0 {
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
    out.raw(b",\"data\":");
    out.string(data);
    out.raw(b"}");
    Ok(())
}

pub(crate) fn normalize(
    request: &Request<'_>,
    model: &str,
    reply: &[u8],
    bytes: &mut Vec<u8>,
) -> Result<()> {
    decisions::document(reply, decisions::REPLY_LIMIT)?;
    if doc::member(reply, "error").is_some_and(|value| value != b"null") {
        return Err("provider returned an error in a success response");
    }
    if let Some(modalities) =
        doc::member(reply, "usage").and_then(|usage| doc::member(usage, "input_tokens_by_modality"))
    {
        for (at, modality) in doc::Elems::new(modalities)
            .ok_or("invalid provider modality usage")?
            .enumerate()
        {
            if at == 16 {
                return Err("provider modality usage exceeds metadata bound");
            }
            fields(modality, &["modality", "tokens"])?;
            let name = member(modality, "modality")?;
            string(name, true)?;
            if name.len() > 128 || token(member(modality, "tokens")?).is_none() {
                return Err("invalid provider modality usage");
            }
        }
    }
    let answers = member(reply, "answers")?;
    if doc::distinct_keys(answers) != Some(request.questions.len()) {
        return Err("provider answer count mismatch");
    }
    let array = request.shape == Shape::Array;
    let mut out = Output::new(bytes, decisions::REPLY_LIMIT);
    out.raw(b"{\"model\":");
    out.string(model);
    out.raw(if array {
        b",\"answers\":["
    } else {
        b",\"answers\":{"
    });
    for (at, question) in request.questions.iter().enumerate() {
        if at != 0 {
            out.raw(b",");
        }
        let answer = member(answers, id_text(&id(b'q', at)))?;
        if !array {
            out.raw(question.name.ok_or("missing keyed question name")?);
            out.raw(b":");
        }
        out.raw(b"{");
        if array {
            if let Some(name) = question.name {
                out.raw(b"\"name\":");
                out.raw(name);
                out.raw(b",");
            }
        }
        match &question.kind {
            Kind::Predicate(_) => {
                if !doc::names(doc::member(answer, "type"), "noul") {
                    return Err("provider answer type mismatch");
                }
                let value = member(answer, "noul")?;
                let probability = probability(value)?;
                if !(0.01..=0.99).contains(&probability) {
                    return Err("invalid noul probability");
                }
                probability_member(answer, "confidence")?;
                out.raw(if array {
                    b"\"type\":\"predicate\",\"probability\":"
                } else {
                    b"\"type\":\"noul\",\"noul\":"
                });
                out.raw(value);
                if !array {
                    out.raw(b",\"confidence\":");
                    out.raw(member(answer, "confidence")?);
                }
            }
            Kind::Choice(options) | Kind::Score(options) => {
                let score = matches!(&question.kind, Kind::Score(_));
                let expected = if score { "score" } else { "choice" };
                if !doc::names(doc::member(answer, "type"), expected) {
                    return Err("provider answer type mismatch");
                }
                probability_member(answer, "confidence")?;
                let probabilities = member(answer, "probabilities")?;
                if doc::distinct_keys(probabilities) != Some(options.len()) {
                    return Err("provider option count mismatch");
                }
                out.raw(b"\"type\":");
                out.string(expected);
                if score {
                    let value = member(answer, "score")?;
                    let number = sonic_rs::from_slice::<f64>(value).map_err(|_| "invalid score")?;
                    if !number.is_finite() || !(0.0..=(options.len() - 1) as f64).contains(&number)
                    {
                        return Err("score outside rubric");
                    }
                    let legend = member(answer, "legend")?;
                    if doc::distinct_keys(legend) != Some(options.len()) {
                        return Err("provider legend mismatch");
                    }
                    for index in 0..options.len() {
                        let digits = [b'0' + index as u8];
                        string(
                            member(legend, core::str::from_utf8(&digits).unwrap_or(""))?,
                            true,
                        )?;
                    }
                    out.raw(b",\"score\":");
                    out.raw(value);
                } else {
                    let chosen = member(answer, "choice")?;
                    let index = options
                        .iter()
                        .enumerate()
                        .find(|(index, _)| doc::names(Some(chosen), id_text(&id(b'c', *index))))
                        .map(|(index, _)| index)
                        .ok_or("unknown provider choice")?;
                    out.raw(b",\"choice\":");
                    out.raw(options[index].value);
                }
                out.raw(b",\"confidence\":");
                out.raw(member(answer, "confidence")?);
                out.raw(if array {
                    b",\"probabilities\":["
                } else {
                    b",\"probabilities\":{"
                });
                for (index, option) in options.iter().enumerate() {
                    if index != 0 {
                        out.raw(b",");
                    }
                    let digits = [b'0' + index as u8];
                    let choice_id = id(b'c', index);
                    let key = if score {
                        core::str::from_utf8(&digits).unwrap_or("")
                    } else {
                        id_text(&choice_id)
                    };
                    let value = member(probabilities, key)?;
                    probability(value)?;
                    if array {
                        out.raw(b"{\"value\":");
                        if score {
                            out.raw(&digits);
                            out.raw(b",\"label\":");
                        }
                        out.raw(option.value);
                        out.raw(b",\"probability\":");
                        out.raw(value);
                        out.raw(b"}");
                    } else {
                        if score {
                            out.string(key);
                        } else {
                            out.raw(option.value);
                        }
                        out.raw(b":");
                        out.raw(value);
                    }
                }
                out.raw(if array { b"]" } else { b"}" });
                if score && !array {
                    out.raw(b",\"legend\":{");
                    for (index, option) in options.iter().enumerate() {
                        if index != 0 {
                            out.raw(b",");
                        }
                        let digits = [b'0' + index as u8];
                        out.string(core::str::from_utf8(&digits).unwrap_or(""));
                        out.raw(b":");
                        out.raw(option.value);
                    }
                    out.raw(b"}");
                }
            }
        }
        out.raw(b"}");
    }
    out.raw(if array { b"]" } else { b"}" });
    if let Some(usage) = doc::member(reply, "usage") {
        let input = doc::member(usage, "total_input_tokens").and_then(token);
        let output = doc::member(usage, "total_output_tokens").and_then(token);
        out.raw(b",\"usage\":{");
        let mut first = true;
        for (native, public) in [
            ("total_input_tokens", "input_tokens"),
            ("total_output_tokens", "output_tokens"),
            ("total_tokens", "total_tokens"),
        ] {
            if let Some(value) = doc::member(usage, native).filter(|value| token(value).is_some()) {
                if public == "output_tokens" && token(value) != Some(0) {
                    continue;
                }
                if public == "total_tokens" && (output != Some(0) || token(value) != input) {
                    continue;
                }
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

fn probability_member(answer: &[u8], key: &str) -> Result<f64> {
    probability(member(answer, key)?)
}

pub(crate) fn token(raw: &[u8]) -> Option<u64> {
    sonic_rs::from_slice::<u64>(raw).ok()
}
