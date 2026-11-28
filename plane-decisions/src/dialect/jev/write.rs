//! The `jev` writer: the classify contract rendered as a System One request.

use crate::ir::classify::Request;
use crate::{codec, doc};

/// The System One request `request` asks of a member, for `upstream` (else the caller's own
/// model), appended to `out`: the model, the one question as a typed-question map, and the window
/// as the state.
pub(crate) fn classification(request: &Request, upstream: Option<&str>, out: &mut Vec<u8>) {
    let mut put = |piece: &[u8]| out.extend_from_slice(piece);
    put(br#"{"model":"#);
    doc::put_string(upstream.unwrap_or_else(|| request.model()), &mut put);
    put(br#","questions":"#);
    request.questions(&mut put);
    put(br#","state":"#);
    request.state(&mut put);
    put(b"}");
}

/// A refusal the kernel decided, its status and message unchanged, in System One's error
/// envelope: a 422 as a whole-body validation failure, any other status as its `error_type`;
/// handed to `put` a piece at a time.
pub(crate) fn refusal(status: u16, text: &str, put: doc::Put<'_>) {
    if status == 422 {
        codec::put_validation_error_body(text, put);
        return;
    }
    let error_type = match status {
        401 => "authentication_error",
        403 => "permission_denied",
        404 => "not_found",
        429 => "rate_limit_error",
        400..=499 => "api_usage_error",
        _ => "internal_error",
    };
    codec::put_error_body(error_type, text, put);
}
