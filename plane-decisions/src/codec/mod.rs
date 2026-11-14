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

/// TypeSafe System One's error envelope (also accepted by the official SDK).
/// See https://api.typesafe.ai/openapi.json and jevcompat SPEC.md §2/§6.
pub(crate) fn error_body(error_type: &str, message: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "detail": {"error_type": error_type, "message": message}
    }))
    .expect("a text-only error envelope serializes")
}

/// A whole-body validation refusal, without inventing a more specific field location.
pub(crate) fn validation_error_body(message: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "detail": [{"loc": ["body"], "msg": message, "type": "value_error"}]
    }))
    .expect("a text-only validation envelope serializes")
}

/// The `{"error": {"code", "message"}}` envelope nanojev (and the classify route) keep.
pub(crate) fn nanojev_error_body(code: &str, message: &str) -> Vec<u8> {
    format!(
        "{{\"error\":{{\"code\":{},\"message\":{}}}}}",
        serde_json::Value::from(code),
        serde_json::Value::from(message),
    )
    .into_bytes()
}

#[cfg(test)]
#[path = "../tests/codec.rs"]
pub(crate) mod tests;
