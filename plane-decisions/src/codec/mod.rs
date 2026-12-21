//! HTTP/JSON usage pointers and local refusal envelopes for decision dialects.

/// JSON pointer to the billable unit count in a successful `systemone` response.
pub const PTR_USAGE_UNITS: &str = "/usage/units";

/// JSON pointer to input token count in a `systemone` response.
pub const PTR_USAGE_INPUT_TOKENS: &str = "/usage/input_tokens";
/// JSON pointer to output token count in a `systemone` response.
pub const PTR_USAGE_OUTPUT_TOKENS: &str = "/usage/output_tokens";

/// JSON pointer to the `nanojev` billing unit count; absence marks usage unread without billing.
pub const PTR_EXECUTION_STATES: &str = "/execution/states";

pub(crate) const FIELD_CONTENT_TYPE: &str = "content-type";

pub(crate) const FIELD_RETRY_AFTER: &str = "retry-after";

pub(crate) const CONTENT_TYPE_JSON: &[u8] = b"application/json";

/// TypeSafe System One error envelope (`https://api.typesafe.ai/openapi.json`).
pub(crate) fn put_error_body(error_type: &str, message: &str, put: crate::doc::Put<'_>) {
    put(br#"{"detail":{"error_type":"#);
    crate::doc::put_string(error_type, &mut *put);
    put(br#","message":"#);
    crate::doc::put_string(message, &mut *put);
    put(b"}}");
}

pub(crate) fn put_validation_error_body(message: &str, put: crate::doc::Put<'_>) {
    put(br#"{"detail":[{"loc":["body"],"msg":"#);
    crate::doc::put_string(message, &mut *put);
    put(br#","type":"value_error"}]}"#);
}

pub(crate) const CLASSIFICATION_UNAVAILABLE: &[u8] = br#"{"error":{"code":"classification_unavailable","message":"classifier result unavailable or malformed"}}"#;

#[cfg(test)]
#[path = "../tests/codec.rs"]
pub(crate) mod tests;
