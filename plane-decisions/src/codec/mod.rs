//! The decision dialects' HTTP/JSON vocabulary and local refusal envelopes. Caller and far-end
//! bodies are relayed as their writers supplied them.

/// The pointer a SUCCESSFUL `systemone` response reports its billable usage count at.
pub const PTR_USAGE_UNITS: &str = "/usage/units";

/// The pointers a SUCCESSFUL `systemone` response reports its input and output tokens at, where it
/// reports them.
pub const PTR_USAGE_INPUT_TOKENS: &str = "/usage/input_tokens";
/// See [`PTR_USAGE_INPUT_TOKENS`].
pub const PTR_USAGE_OUTPUT_TOKENS: &str = "/usage/output_tokens";

/// The pointer a SUCCESSFUL `nanojev` answer states the upstream's own billing unit at: the states
/// its evaluation ran (a success with no count bills the plane's floor and raises 5029).
pub const PTR_EXECUTION_STATES: &str = "/execution/states";

/// The pointer a request names the model it is routed over at: its top-level `model`. Routing
/// metadata, never decision content.
pub const PTR_MODEL: &str = "/model";

/// The envelope member naming the document type of an outbound body.
pub(crate) const FIELD_CONTENT_TYPE: &str = "content-type";

/// The response field a refusal names its wait in: whole seconds until the caller may retry.
pub(crate) const FIELD_RETRY_AFTER: &str = "retry-after";

/// The document type every body of this protocol is.
pub(crate) const CONTENT_TYPE_JSON: &[u8] = b"application/json";

/// Build the bare JSON error object jev's refusal/error shape is: `{"error": {"code": ..,
/// "message": ..}}`.
pub(crate) fn error_body(code: &str, message: &str) -> Vec<u8> {
    const HEAD: &[u8] = b"{\"error\":{\"code\":";
    const MIDDLE: &[u8] = b",\"message\":";
    const TAIL: &[u8] = b"}}";
    // One buffer, sized for the common case (nothing to escape), each string encoded into it as a
    // `Value::String` displays it (serde's compact string encoding): no `Value`, no format string.
    let mut body =
        Vec::with_capacity(HEAD.len() + MIDDLE.len() + TAIL.len() + code.len() + message.len() + 4);
    body.extend_from_slice(HEAD);
    json_string(&mut body, code);
    body.extend_from_slice(MIDDLE);
    json_string(&mut body, message);
    body.extend_from_slice(TAIL);
    body
}

/// Append `text` as a JSON string.
fn json_string(out: &mut Vec<u8>, text: &str) {
    // Writing a `&str` into a `Vec` cannot fail.
    let _ = serde_json::to_writer(&mut *out, text);
}

/// The refusal a classification that could not be answered carries, whole.
pub(crate) const CLASSIFICATION_UNAVAILABLE: &[u8] = br#"{"error":{"code":"classification_unavailable","message":"classifier result unavailable or malformed"}}"#;

#[cfg(test)]
#[path = "../tests/codec.rs"]
pub(crate) mod tests;
