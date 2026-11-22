//! The `openai-decisions` writer: the classify contract rendered as an OpenAI Decisions request.

use crate::doc;
use crate::ir::classify::{Request, INSTRUCTIONS};

/// The OpenAI Decisions request `request` asks of a member, for `upstream` (else the caller's own
/// model), appended to `out`: the window as `input` messages and the one `choice` question, whose
/// choices are the tiers (a value, and the criterion JSON text as its description).
pub(crate) fn classification(request: &Request, upstream: Option<&str>, out: &mut Vec<u8>) {
    let mut put = |piece: &[u8]| out.extend_from_slice(piece);
    put(br#"{"input":["#);
    for (at, (role, text)) in request.messages().enumerate() {
        if at != 0 {
            put(b",");
        }
        put(br#"{"content":"#);
        doc::put_string(text, &mut put);
        put(br#","role":"#);
        doc::put_string(role, &mut put);
        put(br#","type":"message"}"#);
    }
    put(br#"],"model":"#);
    doc::put_string(upstream.unwrap_or(request.model()), &mut put);
    put(br#","questions":[{"choices":["#);
    for (at, tier) in request.tiers().iter().enumerate() {
        if at != 0 {
            put(b",");
        }
        put(br#"{"description":""#);
        tier.criterion(&mut |piece: &[u8]| doc::put_escaped(piece, &mut put));
        put(br#"","value":"#);
        doc::put_string(tier.label(), &mut put);
        put(b"}");
    }
    put(br#"],"instructions":"#);
    doc::put_string(INSTRUCTIONS, &mut put);
    put(br#","name":"complexity","type":"choice"}]}"#);
}
