//! The `nanojev` writer: the classify contract rendered as a NanoJev request.

use crate::doc;
use crate::ir::classify::{Request, Result};

/// The NanoJev request `request` asks of a member, appended to `out`: one state, `complexity`,
/// carrying the one question as a typed-question map and the window as a JSON text. NanoJev only
/// accepts the `states` envelope, so no model is named. Its server refuses a criteria key blank
/// once stripped (`nonempty_text`), so such a tier label is refused before dispatch.
pub(crate) fn classification(request: &Request, out: &mut Vec<u8>) -> Result<()> {
    if request
        .tiers()
        .iter()
        .any(|tier| tier.label().trim().is_empty())
    {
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
