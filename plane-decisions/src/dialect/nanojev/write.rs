//! `nanojev` request and error envelope writer.

use crate::doc;
use crate::ir::classify::{Request, Result};

/// Borrows `states` verbatim while stripping the routing-only `model` field.
pub(crate) fn routed(body: &[u8]) -> Result<[&[u8]; 3]> {
    let states = doc::member(body, "states")
        .filter(|_| doc::member_count(body) == Some(2))
        .filter(|raw| doc::Elems::new(raw).is_some_and(|mut items| items.next().is_some()))
        .ok_or("a routed NanoJev request requires only model and a nonempty states array")?;
    Ok([br#"{"states":"#, states, b"}"])
}

pub(crate) fn classification(request: &Request, out: &mut Vec<u8>) -> Result<()> {
    // NanoJev's Python `str.strip()` rejects blank criteria keys, including ASCII 0x1c..=0x1f.
    if request.tiers().iter().any(|tier| {
        tier.label()
            .chars()
            .all(|c| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
    }) {
        return Err("NanoJev requires each tier label to hold non-whitespace text");
    }
    let mut put = |piece: &[u8]| out.extend_from_slice(piece);
    put(br#"{"states":[{"id":"complexity","questions":"#);
    request.questions(&mut put);
    put(br#","state":""#);
    request.state(&mut |piece: &[u8]| doc::put_escaped(piece, &mut put));
    put(br#""}]}"#);
    Ok(())
}

// NanoJev `serve_decisions.py` renders all error statuses as `{"error": <message>}`.
pub(crate) fn refusal(text: &str, put: doc::Put<'_>) {
    put(br#"{"error":"#);
    doc::put_string(text, &mut *put);
    put(b"}");
}

#[cfg(test)]
mod tests {
    use super::routed;

    #[test]
    fn routed_states_are_borrowed_regardless_of_key_order_and_escapes() {
        let body = br#" {"st\u0061tes" : [ {"state":{"model":"keep"}} ], "mo\u0064el":"alias"} "#;
        let parts = routed(body).unwrap();
        assert_eq!(
            parts.concat(),
            br#"{"states":[ {"state":{"model":"keep"}} ]}"#
        );
        for invalid in [
            br#"{"model":"m"}"#.as_slice(),
            br#"{"model":"m","states":{}}"#,
            br#"{"model":"m","states":[]}"#,
            br#"{"model":"m","states":[{}],"states":[{}]}"#,
            br#"{"model":"m","states":[{}],"extra":1}"#,
        ] {
            assert!(routed(invalid).is_err());
        }
    }
}
