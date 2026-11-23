//! The `gemini-decisions` request writer: the decision IR rendered as Gemini's native Decisions
//! request; no networking, credentials or pricing.

use std::borrow::Cow;

use base64::Engine as _;

use crate::doc;
use crate::ir::classify::{self, INSTRUCTIONS};
use crate::ir::decision::{
    self, fields, id, id_text, member, string, Kind, Output, Request, Result,
};

const MEDIA_LIMIT: usize = 20 * 1024 * 1024;
const MEDIA_URL_HEADER_LIMIT: usize = 256;
const INLINE_MEDIA_REQUIRED: &str = "remote media is unsupported; supply an inline base64 data URL";

/// Why a request for another model is not encoded: the dialect's requests are for [`super::MODEL`].
const MODEL_REQUIRED: &str = "Gemini Decisions requires upstream model gemini-decision-1";

/// Why a classify window with an assistant turn reaches no Gemini member: Gemini's `input` is
/// content with no role, and an assistant turn is never sent as the user's.
const NO_ROLES: &str = "Gemini Decisions input carries no role: a classify window with an assistant message has no gemini-decisions request";

const MULTI_TURN_INSTRUCTIONS: &str = "Select the tier that best describes the complexity of the JSON field latest_user_request, using the context array only as background.";

#[derive(Default)]
struct Media {
    images: usize,
    audio: usize,
    videos: usize,
    decoded: usize,
    parts: usize,
    empty_messages: usize,
}

pub(crate) fn encode(request: &Request<'_>, model: &str, bytes: &mut Vec<u8>) -> Result<()> {
    if model != super::MODEL {
        return Err(MODEL_REQUIRED);
    }
    let mut out = Output::new(bytes, decision::REQUEST_LIMIT);
    out.raw(b"{\"model\":");
    out.string(model);
    out.raw(b",\"input\":[");
    input(request, &mut out)?;
    out.raw(b"],\"questions\":{");
    for (at, question) in request.questions().enumerate() {
        let question = question?;
        if at != 0 {
            out.raw(b",");
        }
        out.string(id_text(&id(b'q', at)));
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

/// The native request a classify `request` asks of a member, for `upstream` (else the caller's own
/// model), appended to `out`, or why it has none. One text part carries the user-only window,
/// and one `choice` question has the tiers as criteria in label order, each the option text
/// `{value, description}` [`encode`] writes for a decision option (the tier label as `value`, its
/// criterion JSON text as `description`, as the `openai-decisions` writer states a tier).
pub(crate) fn classification(
    request: &classify::Request,
    upstream: Option<&str>,
    out: &mut Vec<u8>,
) -> classify::Result<()> {
    let model = upstream.unwrap_or(request.model());
    if model != super::MODEL {
        return Err(MODEL_REQUIRED);
    }
    if request.messages().any(|(role, _)| role != "user") {
        return Err(NO_ROLES);
    }
    let mut context = request.messages().peekable();
    let (_, latest) = context
        .next_back()
        .ok_or("classification window must not be empty")?;
    let mut put = |piece: &[u8]| out.extend_from_slice(piece);
    put(br#"{"model":"#);
    doc::put_string(model, &mut put);
    put(br#","input":[{"type":"text","text":"#);
    let instructions = if context.peek().is_some() {
        // Gemini concatenates adjacent text parts without separators. Preserve turn boundaries
        // by writing a JSON object inside a single text part.
        put(b"\"");
        let mut text = |piece: &[u8]| doc::put_escaped(piece, &mut put);
        text(br#"{"context":["#);
        for (at, (_, message)) in context.enumerate() {
            if at != 0 {
                text(b",");
            }
            doc::put_string(message, &mut text);
        }
        text(br#"],"latest_user_request":"#);
        doc::put_string(latest, &mut text);
        text(b"}");
        put(b"\"");
        MULTI_TURN_INSTRUCTIONS
    } else {
        doc::put_string(latest, &mut put);
        INSTRUCTIONS
    };
    put(br#"}],"questions":{""#);
    put(&id(b'q', 0));
    put(br#"":{"instructions":"#);
    doc::put_string(instructions, &mut put);
    put(br#","type":"choice","criteria":{"#);
    for (at, tier) in request.tiers().iter().enumerate() {
        if at != 0 {
            put(b",");
        }
        put(b"\"");
        put(&id(b'c', at));
        put(br#"":""#);
        let mut text = |piece: &[u8]| doc::put_escaped(piece, &mut put);
        text(br#"{"value":"#);
        doc::put_string(tier.label(), &mut text);
        text(br#","description":""#);
        tier.criterion(&mut |piece: &[u8]| doc::put_escaped(piece, &mut text));
        text(br#""}"#);
        put(b"\"");
    }
    put(b"}}}}");
    Ok(())
}

fn input(request: &Request<'_>, out: &mut Output<'_>) -> Result<()> {
    let mut media = Media::default();
    let raw = request.input;
    if raw.first() == Some(&b'"') {
        string(raw, true)?;
        text_part(raw, None, &mut media, out);
    } else {
        let mut messages = doc::Elems::new(raw).ok_or("input must be text or user messages")?;
        if let Some(first) = messages.next() {
            let mut rest = messages.peekable();
            let multiple = rest.peek().is_some();
            // The lookahead holds only a borrowed span, including for messages with large images.
            for (at, raw) in std::iter::once(first).chain(rest).enumerate() {
                message(raw, multiple.then_some(at + 1), &mut media, out)?;
            }
        }
    }
    for (raw, kind) in [(request.audio, "audio"), (request.videos, "video")] {
        if let Some(raw) = raw.filter(|raw| *raw != b"null") {
            for clip in doc::Elems::new(raw).ok_or("media must be an array")? {
                media_part(clip, kind, &mut media, out)?;
            }
        }
    }
    if media.parts == media.empty_messages {
        return Err("input must not be empty");
    }
    Ok(())
}

fn message(
    raw: &[u8],
    number: Option<usize>,
    media: &mut Media,
    out: &mut Output<'_>,
) -> Result<()> {
    fields(raw, &["type", "role", "content"])?;
    if doc::member(raw, "type").is_some_and(|kind| !doc::names(Some(kind), "message"))
        || !doc::names(doc::member(raw, "role"), "user")
    {
        return Err("Gemini compatibility accepts only user message input");
    }
    let content = member(raw, "content")?;
    if content.first() == Some(&b'"') {
        string(content, true)?;
        text_part(content, number, media, out);
    } else {
        let mut parts = doc::Elems::new(content)
            .ok_or("message content must be text or parts")?
            .peekable();
        if let Some(number) = number.filter(|_| parts.peek().is_none()) {
            message_record(number, MessagePart::Empty, media, out);
            media.empty_messages += 1;
        }
        for part in parts {
            let kind = member(part, "type")?;
            if doc::names(Some(kind), "input_text") {
                fields(part, &["type", "text"])?;
                let text = member(part, "text")?;
                string(text, true)?;
                text_part(text, number, media, out);
            } else if doc::names(Some(kind), "input_image") {
                fields(part, &["type", "image_url"])?;
                let url = member(part, "image_url")?;
                string(url, false)?;
                if let Some(number) = number {
                    message_record(number, MessagePart::Image(media.images + 1), media, out);
                }
                media_part(url, "image", media, out)?;
            } else {
                return Err("unsupported Gemini input content type");
            }
        }
    }
    Ok(())
}

fn separator(media: &mut Media, out: &mut Output<'_>) {
    if media.parts != 0 {
        out.raw(b",");
    }
    media.parts += 1;
}

fn text_part(raw: &[u8], message: Option<usize>, media: &mut Media, out: &mut Output<'_>) {
    if let Some(number) = message {
        message_record(number, MessagePart::Text(raw), media, out);
        return;
    }
    separator(media, out);
    out.raw(b"{\"type\":\"text\",\"text\":");
    out.raw(raw);
    out.raw(b"}");
}

#[derive(Clone, Copy)]
enum MessagePart<'a> {
    Text(&'a [u8]),
    Image(usize),
    Empty,
}

/// Gemini joins adjacent text parts without separators. End each record with a newline and
/// embed text as a JSON string so its quotes, escapes and line breaks stay inside the record.
fn message_record(number: usize, part: MessagePart<'_>, media: &mut Media, out: &mut Output<'_>) {
    separator(media, out);
    out.raw(br#"{"type":"text","text":"#);
    out.quoted(|put| {
        put(br#"{"message":"#);
        put_index(number, put);
        match part {
            MessagePart::Text(text) => {
                put(br#","text":"#);
                put(text);
            }
            MessagePart::Image(image) => {
                put(br#","image":"#);
                put_index(image, put);
            }
            MessagePart::Empty => {}
        }
        put(b"}\n");
    });
    out.raw(b"}");
}

fn put_index(mut number: usize, put: doc::Put<'_>) {
    let mut digits = [0; usize::MAX.ilog10() as usize + 1];
    let mut start = digits.len();
    loop {
        start -= 1;
        digits[start] = b'0' + (number % 10) as u8;
        number /= 10;
        if number == 0 {
            put(&digits[start..]);
            return;
        }
    }
}

/// Read a string span from the validated request, borrowing its contents when there are no escapes.
fn media_string(raw: &[u8]) -> Option<Cow<'_, str>> {
    let [b'"', content @ .., b'"'] = raw else {
        return None;
    };
    if content.contains(&b'\\') {
        sonic_rs::from_slice::<String>(raw).ok().map(Cow::Owned)
    } else {
        core::str::from_utf8(content).ok().map(Cow::Borrowed)
    }
}

/// Decode a bounded escaped URL header while borrowing the payload from the validated JSON span.
fn escaped_media_url_parts(raw: &[u8]) -> Option<(String, &str)> {
    let [b'"', content @ .., b'"'] = raw else {
        return None;
    };
    let mut header_len = 0;
    let separator_len = loop {
        if header_len > MEDIA_URL_HEADER_LIMIT {
            return None;
        }
        match content.get(header_len..)? {
            [b',', ..] => break 1,
            [b'\\', b'u', b'0', b'0', b'2', b'c' | b'C', ..] => break 6,
            [b'\\', b'u', ..] => header_len += 6,
            [b'\\', ..] => header_len += 2,
            [_, ..] => header_len += 1,
            [] => return None,
        }
    };
    let header = &content[..header_len];
    if separator_len == 1 && !header.contains(&b'\\') {
        return None;
    }
    let data = &content[header_len + separator_len..];
    if data.contains(&b'\\') {
        return None;
    }
    let mut quoted = [b'"'; MEDIA_URL_HEADER_LIMIT + 2];
    quoted[1..header_len + 1].copy_from_slice(header);
    let header = sonic_rs::from_slice::<String>(&quoted[..header_len + 2]).ok()?;
    Some((header, core::str::from_utf8(data).ok()?))
}

fn media_part(raw: &[u8], kind: &str, media: &mut Media, out: &mut Output<'_>) -> Result<()> {
    if raw.first() == Some(&b'"') {
        let decoded;
        let (header, data) = match escaped_media_url_parts(raw) {
            Some((header, data)) => {
                decoded = Cow::Owned(header);
                (decoded.as_ref(), data)
            }
            None => {
                decoded = media_string(raw).ok_or("invalid media data URL")?;
                decoded.split_once(',').ok_or(INLINE_MEDIA_REQUIRED)?
            }
        };
        let header = header
            .split_at_checked("data:".len())
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("data:"))
            .map(|(_, header)| header)
            .ok_or(INLINE_MEDIA_REQUIRED)?;
        let (mime, _) = header
            .split_once(';')
            .filter(|(_, marker)| marker.eq_ignore_ascii_case("base64"))
            .ok_or("invalid base64 media type")?;
        let data = if memchr::memchr(b'%', data.as_bytes()).is_some() {
            // A malformed escape leaves a '%' for the base64 validator to reject.
            percent_encoding::percent_decode_str(data)
                .decode_utf8()
                .map_err(|_| "invalid media base64")?
        } else {
            Cow::Borrowed(data)
        };
        emit_media(kind, mime, &data, media, out)
    } else {
        fields(raw, &["content_type", "base64"])?;
        let mime = media_string(member(raw, "content_type")?).ok_or("invalid media type")?;
        let data = media_string(member(raw, "base64")?).ok_or("invalid media base64")?;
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
    let (count, cap, supported): (&mut usize, usize, &[&str]) = match kind {
        "image" => (
            &mut media.images,
            16,
            &[
                "image/png",
                "image/jpeg",
                "image/webp",
                "image/heic",
                "image/heif",
                "image/gif",
                "image/bmp",
                "image/tiff",
            ],
        ),
        "audio" => (
            &mut media.audio,
            4,
            &[
                "audio/wav",
                "audio/mp3",
                "audio/mpeg",
                "audio/aiff",
                "audio/aac",
                "audio/ogg",
                "audio/flac",
                "audio/m4a",
                "audio/opus",
                "audio/webm",
                "audio/l16",
                "audio/alaw",
                "audio/mulaw",
            ],
        ),
        "video" => (
            &mut media.videos,
            2,
            &[
                "video/mp4",
                "video/mpeg",
                "video/mpg",
                "video/mov",
                "video/avi",
                "video/webm",
                "video/wmv",
                "video/x-flv",
                "video/3gpp",
            ],
        ),
        _ => return Err("unsupported media kind"),
    };
    let mime = supported
        .iter()
        .copied()
        .find(|canonical| canonical.eq_ignore_ascii_case(mime))
        .filter(|_| *count != cap)
        .ok_or("unsupported media MIME type or count limit")?;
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
    out.raw(b",\"data\":");
    out.string(data);
    out.raw(b"}");
    Ok(())
}

/// A refusal the kernel decided, its status and message unchanged, in the Decisions error
/// envelope, handed to `put` a piece at a time.
pub(crate) fn refusal(status: u16, text: &str, put: doc::Put<'_>) {
    let kind = match status {
        401 => "authentication_error",
        403 => "permission_error",
        429 => "rate_limit_error",
        400..=499 => "invalid_request_error",
        _ => "server_error",
    };
    put(br#"{"error":{"type":"#);
    doc::put_string(kind, &mut *put);
    put(br#", "code":"decision_request_refused","message":"#);
    doc::put_string(text, &mut *put);
    put(br#", "param":null}}"#);
}

#[cfg(test)]
mod tests {
    use super::{escaped_media_url_parts, MEDIA_URL_HEADER_LIMIT};

    #[test]
    fn escaped_media_url_header_borrows_literal_payload() {
        for prefix in [
            r#""\u0064ata:Image\/PNG;BASE64,"#,
            r#""\u0064ata:Image\/PNG;BASE64\u002c"#,
            r#""data:Image/PNG;BASE64\u002C"#,
        ] {
            let raw = format!(r#"{prefix}/w==""#);
            let (header, data) = escaped_media_url_parts(raw.as_bytes()).unwrap();
            assert_eq!(header, "data:Image/PNG;BASE64");
            assert_eq!(data, "/w==");
            assert_eq!(data.as_ptr(), raw.as_bytes()[prefix.len()..].as_ptr());
        }
    }

    #[test]
    fn escaped_media_url_uses_first_decoded_comma() {
        let raw = br#""data:\\u002cimage/png;base64,AA==""#;
        let (header, data) = escaped_media_url_parts(raw).unwrap();
        assert_eq!(header, r"data:\u002cimage/png;base64");
        assert_eq!(data, "AA==");

        let raw = br#""data:\\\u002cAA==,AA==""#;
        let (header, data) = escaped_media_url_parts(raw).unwrap();
        assert_eq!(header, r"data:\");
        assert_eq!(data, "AA==,AA==");
    }

    #[test]
    fn escaped_media_url_respects_raw_header_limit() {
        let header = "a".repeat(MEDIA_URL_HEADER_LIMIT);
        let raw = format!(r#""{header}\u002cAA==""#);
        let (decoded_header, data) = escaped_media_url_parts(raw.as_bytes()).unwrap();
        assert_eq!(decoded_header, header);
        assert_eq!(data, "AA==");

        let raw = format!(r#""{header}a\u002cAA==""#);
        assert!(escaped_media_url_parts(raw.as_bytes()).is_none());
    }
}
