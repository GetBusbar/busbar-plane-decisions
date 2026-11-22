//! The `jev` writer: the classify contract rendered as a System One request.

use crate::doc;
use crate::ir::classify::Request;

/// The System One request `request` asks of a member, for `upstream` (else the caller's own
/// model), appended to `out`: the model, the one question as a typed-question map, and the window
/// as the state.
pub(crate) fn classification(request: &Request, upstream: Option<&str>, out: &mut Vec<u8>) {
    let mut put = |piece: &[u8]| out.extend_from_slice(piece);
    put(br#"{"model":"#);
    doc::put_string(upstream.unwrap_or(request.model()), &mut put);
    put(br#","questions":"#);
    request.questions(&mut put);
    put(br#","state":"#);
    request.state(&mut put);
    put(b"}");
}
