//! The `nanojev` writer: the classify contract rendered as a NanoJev request.

use crate::doc;
use crate::ir::classify::Request;

/// The NanoJev request `request` asks of a member, appended to `out`: one state, `complexity`,
/// carrying the one question as a typed-question map and the window as a JSON text. NanoJev only
/// accepts the `states` envelope, so no model is named.
pub(crate) fn classification(request: &Request, out: &mut Vec<u8>) {
    let mut put = |piece: &[u8]| out.extend_from_slice(piece);
    put(br#"{"states":[{"id":"complexity","questions":"#);
    request.questions(&mut put);
    put(br#","state":""#);
    request.state(&mut |piece: &[u8]| doc::put_escaped(piece, &mut put));
    put(br#""}]}"#);
}
