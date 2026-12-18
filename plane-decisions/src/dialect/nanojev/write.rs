//! The `nanojev` writer for native and classify requests.

use crate::doc;
use crate::ir::classify::{Request, Result};

/// The caller already named a unique routing model. The only other member must be a
/// nonempty states array. Borrow it verbatim so nested keys and numeric spellings survive.
pub(crate) fn routed(body: &[u8]) -> Result<[&[u8]; 3]> {
    let states = doc::member(body, "states")
        .filter(|_| doc::member_count(body) == Some(2))
        .filter(|raw| doc::Elems::new(raw).is_some_and(|mut items| items.next().is_some()))
        .ok_or("a routed NanoJev request requires only model and a nonempty states array")?;
    Ok([br#"{"states":"#, states, b"}"])
}

/// The NanoJev request `request` asks of a member, appended to `out`: one state, `complexity`,
/// carrying the one question as a typed-question map and the window as a JSON text. NanoJev only
/// accepts the `states` envelope, so no model is named. Its server refuses a criteria key blank
/// once stripped (`nonempty_text`), so such a tier label is refused before dispatch.
pub(crate) fn classification(request: &Request, out: &mut Vec<u8>) -> Result<()> {
    // Python str.strip also treats the four ASCII information separators as whitespace.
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

/// A refusal the kernel decided, its message unchanged, in NanoJev's server error document,
/// `{"error": <words>}` at any status (every refusal its `serve_decisions.py` answers, NanoJev
/// d087a10834a307b972b2062172325beb7d9d3d41), handed to `put` a piece at a time.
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
