// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Strict `multipart/form-data` parser for `jev` (`POST /v1/systemone`, RFC 2046 §5.1.1 / RFC 7578).
//! Rejects ambiguous constructs (preambles, epilogues, folded/duplicate headers, RFC 2231 `*`
//! parameters, quoted backslashes) so the plane and upstream cannot disagree on part boundaries.

use core::ops::Range;

use memchr::memmem;

const FORM_DATA: &[u8] = b"multipart/form-data";
const JSON: &[u8] = b"application/json";
const REQUEST_PART: &[u8] = b"request";
// RFC 2046 §5.1.1 maximum boundary length.
const BOUNDARY_MAX: usize = 70;

pub(crate) const NO_BOUNDARY: &str =
    "The multipart request's content type names no valid boundary.";

pub(crate) const MALFORMED: &str =
    "The multipart request is not a well-formed multipart/form-data body.";

pub(crate) const REQUEST_FIRST: &str =
    "The multipart request's first part must be the JSON request, named request.";

pub(crate) const PART_NAMES: &str =
    "Every part of the multipart request needs a unique, non-empty name.";

pub(crate) const REWRITE_SPLITS: &str =
    "the rewrite's document holds the form's boundary; the plane refuses it";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Form {
    pub(crate) content_type: Vec<u8>,
    boundary: Range<usize>,
    pub(crate) request: Range<usize>,
}

impl Form {
    pub(crate) fn document<'b>(&self, body: &'b [u8]) -> &'b [u8] {
        body.get(self.request.clone()).unwrap_or_default()
    }

    /// Reports whether `content` can replace the `request` part without splitting the form.
    pub(crate) fn accepts_request(&self, body: &[u8], content: &[u8]) -> bool {
        let boundary = &self.content_type[self.boundary.clone()];
        // Reject embedded delimiters or content starting with `--<boundary>` after the header CRLF.
        delimiter(content, 0, boundary).is_none()
            && past_dash_boundary(content, 0, boundary).is_none()
            && body.get(self.request.clone()).is_some()
    }

    /// Replaces the `request` part in place, refusing content that would inject a form boundary.
    pub(crate) fn replace_request(&mut self, body: &mut Vec<u8>, content: &[u8]) -> bool {
        if !self.accepts_request(body, content) {
            return false;
        }
        body.splice(self.request.clone(), content.iter().copied());
        self.request.end = self.request.start + content.len();
        true
    }
}

/// Parses a multipart form and reports whether attachment parts follow `request`; `Ok(None)` for non-multipart.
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
    let mut form = Form {
        boundary,
        request,
        ..Form::default()
    };
    form.content_type.extend_from_slice(content_type);
    Ok(Some((form, has_attachments)))
}

fn is_form(content_type: &[u8]) -> bool {
    media_type(content_type).eq_ignore_ascii_case(FORM_DATA)
}

fn media_type(value: &[u8]) -> &[u8] {
    let end = memchr::memchr(b';', value).unwrap_or(value.len());
    value[..end].trim_ascii()
}

// RFC 2046 §5.1.1: 1..=70 `bchars`, not ending in space.
fn boundary_of(content_type: &[u8]) -> Result<Range<usize>, &'static str> {
    let start = memchr::memchr(b';', content_type).unwrap_or(content_type.len());
    let mut found = None;
    params(
        content_type,
        start,
        token,
        |_| NO_BOUNDARY,
        |name, value| {
            let param = &content_type[name];
            if param.contains(&b'*') {
                return Err(NO_BOUNDARY);
            }
            if param.eq_ignore_ascii_case(b"boundary") && found.replace(value).is_some() {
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

fn request_part(body: &[u8], boundary: &[u8]) -> Result<(Range<usize>, bool), &'static str> {
    // Reject any preamble before the opening boundary.
    let mut at = past_dash_boundary(body, 0, boundary).ok_or(MALFORMED)?;
    let mut names = crate::doc::SmallSet::new();
    let mut request = None;
    loop {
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
        // Search from the CRLF opening the part so boundaries inside headers or at byte 0 of content fail closed.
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

#[derive(Default)]
struct PartHeaders {
    disposition: Option<Range<usize>>,
    content_type: Option<Range<usize>>,
}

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

// Rejects RFC 2231 `*` parameters (including `name*`, `name*0`, `name*0*`) and duplicate `name`.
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
    let is_name_ext =
        |p: &[u8]| p.len() > 4 && p[..4].eq_ignore_ascii_case(b"name") && p[4] == b'*';
    let mut name = None;
    params(
        line,
        at,
        |b| token(b) || matches!(b, b'{' | b'}'),
        |name| {
            if name.eq_ignore_ascii_case(b"name") || is_name_ext(name) {
                PART_NAMES
            } else {
                MALFORMED
            }
        },
        |param, value| {
            let param = &line[param];
            if param.contains(&b'*') {
                return Err(if is_name_ext(param) {
                    PART_NAMES
                } else {
                    MALFORMED
                });
            }
            if param.eq_ignore_ascii_case(b"name") && name.replace(value).is_some() {
                return Err(PART_NAMES);
            }
            Ok(())
        },
    )?;
    name.ok_or(PART_NAMES)
}

// Rejects backslashes and control chars inside quoted values to prevent parser discrepancies.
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

fn past_dash_boundary(body: &[u8], at: usize, boundary: &[u8]) -> Option<usize> {
    let end = at + 2 + boundary.len();
    let opens = body.get(at..at + 2) == Some(&b"--"[..]) && body.get(at + 2..end) == Some(boundary);
    opens.then_some(end)
}

fn past_crlf(body: &[u8], at: usize) -> Option<usize> {
    (body.get(at..at + 2) == Some(&b"\r\n"[..])).then_some(at + 2)
}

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

// RFC 9110 `tchar`.
fn token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

// RFC 2046 `bchars`.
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
            b"multipart/form-data; boundary=a; boundary*=utf-8''b",
            b"multipart/form-data; boundary=a; boundary*0=b",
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
            // The name twice, or RFC 2231 extended name parameters.
            &b"--b0\r\nContent-Disposition: form-data; name=request; name=img\r\n\r\n{}\r\n--b0--"
                [..],
            b"--b0\r\nContent-Disposition: form-data; name*=request\r\n\r\n{}\r\n--b0--",
            b"--b0\r\nContent-Disposition: form-data; name=img; name*0=request\r\n\r\n{}\r\n--b0--",
            b"--b0\r\nContent-Disposition: form-data; name=img; name*0*=utf-8''request\r\n\r\n{}\r\n--b0--",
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
            // A delimiter among the header lines; content opening with the boundary; RFC 2231 filename*.
            b"--b0\r\nContent-Disposition: form-data; name=request\r\n--b0: x\r\n\r\n{}\r\n--b0--",
            b"--b0\r\nContent-Disposition: form-data; name=request\r\n\r\n--b0{}\r\n--b0--",
            b"--b0\r\nContent-Disposition: form-data; name=request; filename*=utf-8''a.json\r\n\r\n{}\r\n--b0--",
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
