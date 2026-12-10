//! The decision dialects' HTTP/JSON vocabulary and local refusal envelopes. Caller and far-end
//! bodies are relayed as their writers supplied them.

/// The pointer a SUCCESSFUL `systemone` response reports its billable usage count at.
pub const PTR_USAGE_UNITS: &str = "/usage/units";

/// The pointers a SUCCESSFUL `systemone` response reports its input and output tokens at, where it
/// reports them.
pub const PTR_USAGE_INPUT_TOKENS: &str = "/usage/input_tokens";
/// See [`PTR_USAGE_INPUT_TOKENS`].
pub const PTR_USAGE_OUTPUT_TOKENS: &str = "/usage/output_tokens";

/// The pointer a SUCCESSFUL `nanojev` answer states the upstream's own billing unit at: the number
/// of states its evaluation ran. A success without a count bills no decision (it is stated usage-unread)
/// and logs a usage diagnostic.
pub const PTR_EXECUTION_STATES: &str = "/execution/states";

/// The envelope member naming the document type of an outbound body.
pub(crate) const FIELD_CONTENT_TYPE: &str = "content-type";

/// The provider's retry advice: a delay in seconds or an HTTP date.
pub(crate) const FIELD_RETRY_AFTER: &str = "retry-after";

/// The document type every body of this protocol is.
pub(crate) const CONTENT_TYPE_JSON: &[u8] = b"application/json";

/// TypeSafe System One's error envelope (also accepted by the official SDK),
/// `{"detail": {"error_type": .., "message": ..}}`, handed to `put` a piece at a time.
/// See https://api.typesafe.ai/openapi.json and jevcompat SPEC.md §2/§6.
pub(crate) fn put_error_body(error_type: &str, message: &str, put: crate::doc::Put<'_>) {
    put(br#"{"detail":{"error_type":"#);
    crate::doc::put_string(error_type, &mut *put);
    put(br#","message":"#);
    crate::doc::put_string(message, &mut *put);
    put(b"}}");
}

/// A whole-body validation refusal, without inventing a more specific field location,
/// handed to `put` a piece at a time.
pub(crate) fn put_validation_error_body(message: &str, put: crate::doc::Put<'_>) {
    put(br#"{"detail":[{"loc":["body"],"msg":"#);
    crate::doc::put_string(message, &mut *put);
    put(br#","type":"value_error"}]}"#);
}

/// The refusal a classification that could not be answered carries, whole: the classify route's own
/// `{"error": {"code", "message"}}` envelope.
pub(crate) const CLASSIFICATION_UNAVAILABLE: &[u8] = br#"{"error":{"code":"classification_unavailable","message":"classifier result unavailable or malformed"}}"#;

#[cfg(test)]
#[path = "../tests/codec.rs"]
pub(crate) mod tests;
