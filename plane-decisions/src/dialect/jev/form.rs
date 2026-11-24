// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Jev's `multipart/form-data` request (TypeSafe's published OpenAPI 0.2.0, `POST /v1/systemone`):
//! the JSON request as the first part, named `request`, then each image as its own part, every
//! part under a unique, non-empty name. The body grammar is RFC 2046 §5.1.1's; the form's, RFC
//! 7578's.
//!
//! The plane relays the form under the caller's document type, with model splices and hook
//! rewrites limited to the request part. It rejects a preamble, boundaries without a leading
//! CRLF after the first boundary, folded part headers, repeated `Content-Type` or `Content-Disposition` within a
//! part, repeated `name` parameters or the RFC 2231 `name*` spelling, backslashes in quoted
//! parameters, and epilogues after the closing delimiter.

use core::ops::Range;
use std::collections::BTreeSet;

use memchr::memmem;

/// The media type a form is.
const FORM_DATA: &[u8] = b"multipart/form-data";

/// The media type the request part is (the spec's `encoding.request.contentType`).
const JSON: &[u8] = b"application/json";

/// The name the request part has, first.
const REQUEST_PART: &[u8] = b"request";

/// The longest boundary RFC 2046 §5.1.1 admits.
const BOUNDARY_MAX: usize = 70;

/// The words a form whose document type names no valid boundary is refused in.
pub(crate) const NO_BOUNDARY: &str =
    "The multipart request's content type names no valid boundary.";

/// The words a body that is no well-formed form is refused in.
pub(crate) const MALFORMED: &str =
    "The multipart request is not a well-formed multipart/form-data body.";

/// The words a form whose first part is not the JSON request is refused in.
pub(crate) const REQUEST_FIRST: &str =
    "The multipart request's first part must be the JSON request, named request.";

/// The words a form with a part named twice, or not at all, is refused in.
pub(crate) const PART_NAMES: &str =
    "Every part of the multipart request needs a unique, non-empty name.";

/// The words a hook's rewrite is refused in when its document would split the form.
pub(crate) const REWRITE_SPLITS: &str =
    "the rewrite's document holds the form's boundary; the plane refuses it";

/// A form the plane read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Form {
    /// The caller's document type, as sent: the far end reads the form under its boundary.
    pub(crate) content_type: Vec<u8>,
    /// Where the boundary sits in [`Self::content_type`].
    boundary: Range<usize>,
    /// Where the request part's content sits in the body.
    pub(crate) request: Range<usize>,
}

impl Form {
    /// The request part's content in `body`, the form this was read from.
    pub(crate) fn document<'b>(&self, body: &'b [u8]) -> &'b [u8] {
        body.get(self.request.clone()).unwrap_or_default()
    }

    /// `body` with the request part's content replaced by `content` (a hook's rewrite), where
    /// `content` holds none of the form's delimiters: whether it was. Every other byte stays.
    pub(crate) fn replace_request(&mut self, body: &mut Vec<u8>, content: &[u8]) -> bool {
        let boundary = &self.content_type[self.boundary.clone()];
        // The content follows the CRLF that ends its part's header lines: it may neither hold a
        // delimiter nor open with the boundary's dashes.
        if delimiter(content, 0, boundary).is_some()
            || past_dash_boundary(content, 0, boundary).is_some()
            || body.get(self.request.clone()).is_none()
        {
            return false;
        }
        body.splice(self.request.clone(), content.iter().copied());
        self.request.end = self.request.start + content.len();
        true
    }
}

/// Read the form and whether it has attachments when `types` names `multipart/form-data`.
/// A form must have a single document type and be readable by both the plane and the far end.
/// Returns `Ok(None)` for a request with no multipart document type.
pub(crate) fn read<'t>(
    types: impl Iterator<Item = &'t [u8]>,
    body: &[u8],
) -> Result<Option<(Form, bool)>, &'static str> {
    let (mut first, mut count, mut form) = (None, 0_usize, false);
    for content_type in types {
        form |= is_form(content_type);
        count += 1;
        first = first.or(Some(content_type));
    }
    let Some(content_type) = first.filter(|_| form) else {
        return Ok(None);
    };
    if count > 1 {
        return Err(MALFORMED);
    }
    let boundary = boundary_of(content_type)?;
    let (request, has_attachments) = request_part(body, &content_type[boundary.clone()])?;
    // The form owns the document type it was read under: the session keeps it for every attempt.
    let mut form = Form {
        boundary,
        request,
        ..Form::default()
    };
    form.content_type.extend_from_slice(content_type);
    Ok(Some((form, has_attachments)))
}

/// Whether a document type's media type is `multipart/form-data`.
fn is_form(content_type: &[u8]) -> bool {
    media_type(content_type).eq_ignore_ascii_case(FORM_DATA)
}

/// A header value's media type: up to its first parameter, without surrounding space.
fn media_type(value: &[u8]) -> &[u8] {
    let end = memchr::memchr(b';', value).unwrap_or(value.len());
    value[..end].trim_ascii()
}

/// Where a form's document type states its one boundary: 1 to 70 RFC 2046 `bchars`, not ending in
/// a space.
fn boundary_of(content_type: &[u8]) -> Result<Range<usize>, &'static str> {
    let start = memchr::memchr(b';', content_type).unwrap_or(content_type.len());
    let mut found = None;
    params(
        content_type,
        start,
        token,
        |_| NO_BOUNDARY,
        |name, value| {
            if content_type[name].eq_ignore_ascii_case(b"boundary")
                && found.replace(value).is_some()
            {
                return Err(NO_BOUNDARY);
            }
            Ok(())
        },
    )?;
    let at = found.ok_or(NO_BOUNDARY)?;
    let boundary = &content_type[at.clone()];
    let sound = !boundary.is_empty()
        && boundary.len() <= BOUNDARY_MAX
        && boundary.last() != Some(&b' ')
        && boundary.iter().all(|b| bchar(*b));
    sound.then_some(at).ok_or(NO_BOUNDARY)
}

/// Find the request part's content range and whether any other parts are present.
fn request_part(body: &[u8], boundary: &[u8]) -> Result<(Range<usize>, bool), &'static str> {
    // No preamble: the body opens with the first boundary.
    let mut at = past_dash_boundary(body, 0, boundary).ok_or(MALFORMED)?;
    let mut names = BTreeSet::new();
    let mut request = None;
    loop {
        // Both delimiter forms allow transport padding. The closing delimiter can end at EOF.
        let closing = body.get(at..at + 2) == Some(&b"--"[..]);
        if closing {
            at += 2;
        }
        while matches!(body.get(at), Some(b' ' | b'\t')) {
            at += 1;
        }
        if closing {
            let rest = &body[at..];
            if !rest.is_empty() && rest != b"\r\n" {
                return Err(MALFORMED);
            }
            return request.map(|at| (at, names.len() > 1)).ok_or(REQUEST_FIRST);
        }
        at = past_crlf(body, at).ok_or(MALFORMED)?;
        let (headers, content_start) = part_headers(body, at)?;
        // The next delimiter, sought from the CRLF that opened the part: one inside the part's
        // header lines, or made of the CRLF that ends them and content opening with the
        // boundary, is a delimiter to a reader that splits the body first, so it is refused.
        let content_end = delimiter(body, at - 2, boundary)
            .filter(|end| *end >= content_start)
            .ok_or(MALFORMED)?;
        at = content_end + 4 + boundary.len();
        let name = part_name(body, headers.disposition.ok_or(PART_NAMES)?)?;
        let name = &body[name];
        if name.is_empty() || !names.insert(name) {
            return Err(PART_NAMES);
        }
        if request.is_none() {
            let json = headers
                .content_type
                .is_none_or(|t| media_type(&body[t]).eq_ignore_ascii_case(JSON));
            if name != REQUEST_PART || !json {
                return Err(REQUEST_FIRST);
            }
            request = Some(content_start..content_end);
        }
    }
}

/// The part headers the plane reads, each where its value sits.
#[derive(Default)]
struct PartHeaders {
    disposition: Option<Range<usize>>,
    content_type: Option<Range<usize>>,
}

/// A part's header lines from `at` to the empty line that ends them: the two the plane reads (each
/// written once), and where the part's content starts. A line that is no `name: value` field, or
/// holds a bare CR or LF, is refused.
fn part_headers(body: &[u8], mut at: usize) -> Result<(PartHeaders, usize), &'static str> {
    let mut headers = PartHeaders::default();
    loop {
        let end = at + memmem::find(&body[at..], b"\r\n").ok_or(MALFORMED)?;
        if end == at {
            return Ok((headers, at + 2));
        }
        let line = &body[at..end];
        let colon = memchr::memchr(b':', line).ok_or(MALFORMED)?;
        let name = &line[..colon];
        if name.is_empty()
            || !name.iter().all(|b| token(*b))
            || memchr::memchr2(b'\r', b'\n', line).is_some()
        {
            return Err(MALFORMED);
        }
        let value = at + colon + 1..end;
        let slot = if name.eq_ignore_ascii_case(b"content-disposition") {
            Some(&mut headers.disposition)
        } else if name.eq_ignore_ascii_case(b"content-type") {
            Some(&mut headers.content_type)
        } else {
            None
        };
        if let Some(slot) = slot {
            if slot.replace(value).is_some() {
                return Err(MALFORMED);
            }
        }
        at = end + 2;
    }
}

/// The `name` a part's `Content-Disposition: form-data; name=...` value (at `value` in `body`)
/// states, written once and never in the `name*` spelling RFC 7578 §4.2 forbids.
fn part_name(body: &[u8], value: Range<usize>) -> Result<Range<usize>, &'static str> {
    let line = &body[..value.end];
    let mut at = value.start;
    while matches!(line.get(at), Some(b' ' | b'\t')) {
        at += 1;
    }
    let kind = at;
    while line.get(at).is_some_and(|b| token(*b)) {
        at += 1;
    }
    if !line[kind..at].eq_ignore_ascii_case(b"form-data") {
        return Err(MALFORMED);
    }
    let mut name = None;
    params(
        line,
        at,
        |b| token(b) || matches!(b, b'{' | b'}'),
        |name| {
            if name.eq_ignore_ascii_case(b"name") || name.eq_ignore_ascii_case(b"name*") {
                PART_NAMES
            } else {
                MALFORMED
            }
        },
        |param, value| {
            let param = &line[param];
            if param.eq_ignore_ascii_case(b"name*") {
                return Err(PART_NAMES);
            }
            if param.eq_ignore_ascii_case(b"name") && name.replace(value).is_some() {
                return Err(PART_NAMES);
            }
            Ok(())
        },
    )?;
    name.ok_or(PART_NAMES)
}

/// The `; name=value` parameters of a header value from `at` (a `;`, or its end), each handed to
/// `each` as where its name and its value sit (a quoted value without its quotes). A parameter
/// that does not parse, or a quoted value holding a backslash or a control character (an escape
/// two readers may read two ways), is `Err`.
fn params(
    bytes: &[u8],
    mut at: usize,
    is_token: impl Fn(u8) -> bool,
    reason: impl Fn(&[u8]) -> &'static str,
    mut each: impl FnMut(Range<usize>, Range<usize>) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let space = |bytes: &[u8], mut at: usize| {
        while matches!(bytes.get(at), Some(b' ' | b'\t')) {
            at += 1;
        }
        at
    };
    let word = |bytes: &[u8], mut at: usize| {
        while bytes.get(at).is_some_and(|b| is_token(*b)) {
            at += 1;
        }
        at
    };
    loop {
        at = space(bytes, at);
        match bytes.get(at) {
            None => return Ok(()),
            Some(b';') => at = space(bytes, at + 1),
            Some(_) => return Err(reason(&[])),
        }
        let name = at..word(bytes, at);
        let malformed = reason(&bytes[name.clone()]);
        if name.is_empty() || bytes.get(name.end) != Some(&b'=') {
            return Err(malformed);
        }
        at = name.end + 1;
        let value = if bytes.get(at) == Some(&b'"') {
            let start = at + 1;
            let end = start
                + memchr::memchr(b'"', bytes.get(start..).ok_or(malformed)?).ok_or(malformed)?;
            if bytes[start..end]
                .iter()
                .any(|b| *b == b'\\' || b.is_ascii_control())
            {
                return Err(malformed);
            }
            at = end + 1;
            start..end
        } else {
            let value = at..word(bytes, at);
            if value.is_empty() {
                return Err(malformed);
            }
            at = value.end;
            value
        };
        each(name, value)?;
    }
}

/// Past `--` and the boundary at `at`, where they are there.
fn past_dash_boundary(body: &[u8], at: usize, boundary: &[u8]) -> Option<usize> {
    let end = at + 2 + boundary.len();
    let opens = body.get(at..at + 2) == Some(&b"--"[..]) && body.get(at + 2..end) == Some(boundary);
    opens.then_some(end)
}

/// Past the CRLF at `at`, where it is there.
fn past_crlf(body: &[u8], at: usize) -> Option<usize> {
    (body.get(at..at + 2) == Some(&b"\r\n"[..])).then_some(at + 2)
}

/// Where the first delimiter (CRLF, `--`, the boundary) at or after `from` starts: the end of the
/// content before it. Each place the boundary occurs is judged, overlapping ones too.
fn delimiter(body: &[u8], from: usize, boundary: &[u8]) -> Option<usize> {
    let finder = memmem::Finder::new(boundary);
    let mut search = from + 4;
    loop {
        let hit = search + finder.find(body.get(search..)?)?;
        if &body[hit - 4..hit] == b"\r\n--" {
            return Some(hit - 4);
        }
        search = hit + 1;
    }
}

/// An RFC 9110 `tchar`.
fn token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// An RFC 2046 `bchars` character.
fn bchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"'()+_,-./:=? ".contains(&b)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TYPE: &[u8] = b"multipart/form-data; boundary=b0";

    fn form(body: &[u8]) -> Result<Option<(Form, bool)>, &'static str> {
        read([TYPE].into_iter(), body)
    }

    #[test]
    fn mime_disposition_allows_braces_in_unquoted_parameter_values() {
        let line = b"form-data; name=image; filename=image{1}.png";
        let name = part_name(line, 0..line.len()).unwrap();
        assert_eq!(&line[name], b"image");
        assert!(boundary_of(b"multipart/form-data; boundary=b; x={v}").is_err());
    }

    #[test]
    fn disposition_syntax_is_distinct_from_a_missing_or_duplicate_part_name() {
        for (line, reason) in [
            (
                br#"form-data; name=image; filename="open"#.as_slice(),
                MALFORMED,
            ),
            (b"form-data; filename=image", PART_NAMES),
            (b"form-data; name*= ", PART_NAMES),
            (b"form-data; name=image; name=second", PART_NAMES),
        ] {
            assert_eq!(part_name(line, 0..line.len()), Err(reason));
        }
    }

    #[test]
    fn a_json_request_is_no_form() {
        assert_eq!(
            read([&b"application/json"[..]].into_iter(), b"{}"),
            Ok(None)
        );
        assert_eq!(read(core::iter::empty(), b"{}"), Ok(None));
    }

    #[test]
    fn the_request_part_is_found_where_it_sits() {
        let body = b"--b0\r\nContent-Disposition: form-data; name=\"request\"\r\n\r\n{}\r\n--b0\r\ncontent-disposition: Form-Data; filename=\"a;b.png\"; name=img\r\n\r\n\x89\r\n--b\r\n--b0--\r\n";
        let (read, has_attachments) = form(body).unwrap().unwrap();
        assert_eq!(read.document(body), b"{}");
        assert_eq!(read.content_type, TYPE);
        assert!(has_attachments);
    }

    #[test]
    fn closing_delimiter_allows_transport_padding() {
        let form_with_suffix = |suffix: &[u8]| {
            let body = [
                &b"--b0\r\nContent-Disposition: form-data; name=request\r\n\r\n{}\r\n--b0--"[..],
                suffix,
            ]
            .concat();
            form(&body)
        };
        for suffix in [&b" \t "[..], b"\t \r\n"] {
            assert!(matches!(form_with_suffix(suffix), Ok(Some((_, false)))));
        }
        for suffix in [&b" \t\n"[..], b" \tspurious", b" \t\r\nepilogue"] {
            assert_eq!(form_with_suffix(suffix), Err(MALFORMED));
        }
    }

    #[test]
    fn the_boundary_is_one_and_sound() {
        let quoted = b"Multipart/Form-Data ; boundary=\"a b:c\"";
        assert_eq!(boundary_of(quoted).map(|at| &quoted[at]), Ok(&b"a b:c"[..]));
        for refused in [
            &b"multipart/form-data"[..],
            b"multipart/form-data; boundary=",
            b"multipart/form-data; boundary=\"a \"",
            b"multipart/form-data; boundary=a; boundary=b",
            b"multipart/form-data; boundary=a\\b",
        ] {
            assert_eq!(boundary_of(refused), Err(NO_BOUNDARY));
        }
        let long = [b'a'; BOUNDARY_MAX + 1];
        let mut value = b"multipart/form-data; boundary=".to_vec();
        value.extend_from_slice(&long);
        assert_eq!(boundary_of(&value), Err(NO_BOUNDARY));
    }

    #[test]
    fn a_form_two_readers_could_read_two_ways_is_refused() {
        let part = b"--b0\r\nContent-Disposition: form-data; name=\"request\"\r\n\r\n{}\r\n";
        let with = |head: &[u8], tail: &[u8]| {
            let mut body = head.to_vec();
            body.extend_from_slice(part);
            body.extend_from_slice(tail);
            body
        };
        // A preamble, a close followed by more, an unclosed form.
        assert_eq!(form(&with(b"x\r\n", b"--b0--")), Err(MALFORMED));
        assert_eq!(form(&with(b"", b"--b0--\r\n--b0\r\n")), Err(MALFORMED));
        assert_eq!(form(&with(b"", b"")), Err(MALFORMED));
        assert!(form(&with(b"", b"--b0--")).unwrap().is_some());
        for refused in [
            // The name twice, or spelled name*.
            &b"--b0\r\nContent-Disposition: form-data; name=request; name=img\r\n\r\n{}\r\n--b0--"
                [..],
            b"--b0\r\nContent-Disposition: form-data; name*=request\r\n\r\n{}\r\n--b0--",
            // A backslash in a quoted name.
            b"--b0\r\nContent-Disposition: form-data; name=\"req\\uest\"\r\n\r\n{}\r\n--b0--",
        ] {
            assert_eq!(
                form(refused),
                Err(PART_NAMES),
                "{}",
                String::from_utf8_lossy(refused)
            );
        }
        for refused in [
            // The disposition twice; a bare LF in a header; a folded header.
            &b"--b0\r\nContent-Disposition: form-data; name=request\r\nContent-Disposition: form-data; name=x\r\n\r\n{}\r\n--b0--"[..],
            b"--b0\r\nContent-Disposition: form-data; name=request\nX: y\r\n\r\n{}\r\n--b0--",
            b"--b0\r\nContent-Disposition: form-data;\r\n name=request\r\n\r\n{}\r\n--b0--",
            // A delimiter among the header lines; content opening with the boundary.
            b"--b0\r\nContent-Disposition: form-data; name=request\r\n--b0: x\r\n\r\n{}\r\n--b0--",
            b"--b0\r\nContent-Disposition: form-data; name=request\r\n\r\n--b0{}\r\n--b0--",
        ] {
            assert_eq!(form(refused), Err(MALFORMED), "{}", String::from_utf8_lossy(refused));
        }
        // Two document types, one a form.
        assert_eq!(
            read(
                [TYPE, b"application/json"].into_iter(),
                &with(b"", b"--b0--")
            ),
            Err(MALFORMED)
        );
    }

    #[test]
    fn a_rewrite_replaces_the_request_part_alone_and_never_splits_the_form() {
        let body = b"--b0\r\nContent-Disposition: form-data; name=\"request\"\r\n\r\n{}\r\n--b0\r\nContent-Disposition: form-data; name=img\r\n\r\nX\r\n--b0-- \t\r\n";
        let (mut read, _) = form(body).unwrap().unwrap();
        let mut kept = body.to_vec();
        assert!(read.replace_request(&mut kept, br#"{"a":1}"#));
        assert_eq!(read.document(&kept), br#"{"a":1}"#);
        assert!(kept.ends_with(
            b"\r\n--b0\r\nContent-Disposition: form-data; name=img\r\n\r\nX\r\n--b0-- \t\r\n"
        ));
        assert!(!read.replace_request(&mut kept, b"{}\r\n--b0\r\n"));
        assert!(!read.replace_request(&mut kept, b"--b0{}"));
        assert_eq!(read.document(&kept), br#"{"a":1}"#);
    }
}
