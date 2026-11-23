// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The decisions plane's `Open` and `Plane` impls (IF §8.6): routes, dialects and classes in `describe`,
//! the request read for its model, the one upstream decision call, the far end's answer relayed and its
//! usage stated, a hook's rewrite and the sessionless refusal.

use std::collections::BTreeSet;
use std::sync::Mutex;

use busbar_plugin_abi::fail::{fact, failed, refused, Fail};
use busbar_plugin_abi::host::{level, Host};
use busbar_plugin_abi::need::ChainBytes;
use busbar_plugin_abi::plane::{
    self, tag, AttemptRec, Forward, PlaneReq, RefusalRec, Respond, Target, UsageRec,
};
use busbar_plugin_abi::plugin::{Describe, Endpoints, Open};
use busbar_plugin_abi::records::{tag as rtag, Out, Records, U32Rec, Writer};
use busbar_plugin_abi::types::Bytes;
use busbar_plugin_abi::Plane;

use crate::classification;
use crate::codec::{decisions, gemini};
use crate::codec::{CONTENT_TYPE_JSON, FIELD_CONTENT_TYPE};
use crate::cold::{self, respond_local};
use crate::doc;
use crate::driven::{
    self, tail, At, FarEndReading, ModelRead, RelayedFields, Source, UnreadableUsage,
};
use crate::listing;
use crate::multipart;
use crate::ops;
use crate::settings;

/// `RouteRec.methods`: the POST bit. IF gap: the MIN-3 abi names no method bits; this is the kept encoding
/// of the old route table (`METHOD_GET` = 1, `METHOD_POST` = 1 << 2), as the loader's plane adapter decodes.
const METHOD_POST: u32 = 1 << 2;

/// `RouteRec.methods`: the GET bit (the old route table's `METHOD_GET` = 1).
const METHOD_GET: u32 = 1;

/// The methods this plane implements: the four every plane has, a hook's rewrite and the refusal render.
const METHODS: u64 = plane::M_REQUEST
    | plane::M_UPSTREAM
    | plane::M_PIECE
    | plane::M_END
    | plane::M_REWRITE
    | plane::M_RENDER;

/// The words an attempt is declined in when the member speaks a dialect this plane does not.
pub(crate) const FOREIGN_DIALECT: &str = "the member speaks a dialect the decisions plane does not";

/// One opened instance. It holds no data; the only state is which unreadable counts it has warned of.
#[derive(Debug, Default)]
pub struct Decisions {
    /// The `decisions:` block this instance was opened with: the model listing reads each member's
    /// `catalog` entry from it.
    settings: Vec<u8>,
    /// Each `(dialect, member)` whose unreadable count this instance has warned of: unreadable usage is
    /// benign-recurring, warned once per instance and member, and logged at debug after that.
    unreadable: Mutex<BTreeSet<(u32, &'static str)>>,
}

impl Decisions {
    /// RENDER_CATALOG: the members core lists (`arg`: one CAT_MEMBER each), as the jev dialect's
    /// `{"models":[...]}`, one answer: RESPOND, the document type, one BODY, END.
    fn render_listing(&self, arg: &[u8], out: &mut Out<'_>) -> Result<(), Fail> {
        let mut body = listing::HEAD.to_vec();
        let mut first = true;
        for record in Records::new(arg) {
            let record = record?;
            if record.tag == tag::CAT_MEMBER {
                listing::push_model(&mut body, &self.settings, record.text()?, first);
                first = false;
            }
        }
        body.extend_from_slice(listing::TAIL);
        out.put_pod(
            tag::RESPOND,
            &Respond {
                status: 200,
                flags: 0,
            },
        )?;
        out.put_pair(rtag::PAIR, FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)?;
        if out.put(tag::BODY, &body).is_err() {
            return Err(Fail::failed(failed::F_LIMIT));
        }
        out.put(tag::END, &[])?;
        Ok(())
    }

    /// Whether an unreadable count at `member` in `dialect` is the first this instance has met.
    fn first_unreadable(&self, dialect: u32, member: &'static str) -> bool {
        self.unreadable
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((dialect, member))
    }
}

/// One request's state, from `request` to `end`.
#[derive(Debug, Default)]
pub struct Session {
    /// The route's dialect ([`tail::DIALECTS`] index): the envelope of this plane's own refusals.
    dialect: u32,
    /// The classification request, on the classification route.
    classification: Option<classification::Request>,
    /// The request body, as the caller sent it (or as a hook's rewrite left it).
    body: Vec<u8>,
    /// Jev's `multipart/form-data` request: the caller's document type and where the JSON request
    /// part sits in `body`. `None`: `body` is the JSON request itself.
    form: Option<multipart::Form>,
    /// The top-level `model` the caller named, as the one read of the body found it.
    named: Option<ModelRead>,
    /// Where that `model`'s value sits in `body`: the place an attempt splices the member's model.
    model_at: Option<At>,
    /// The caller's fields the far end receives, kept from `request` for every attempt.
    caller: RelayedFields,
    /// The dialect of the member this attempt goes to.
    far_dialect: u32,
    /// The far end's answer, read as it is relayed (a new one per attempt).
    reading: FarEndReading,
    /// The far end's status, read off its head; the request fee is judged on it.
    status: Option<u32>,
    /// A classification's far-end answer, kept to normalize it at the end.
    classified: Vec<u8>,
    /// The classification answer outgrew [`classification::MAX_BYTES`].
    overflow: bool,
    /// Bounded serialized body for the current translated attempt.
    encoded: Vec<u8>,
    /// Candidate validation failed before egress; rendered if no candidate can serve it.
    invalid: Option<&'static str>,
    /// Native retry advice retained until the bounded response has been validated.
    retry_after: Vec<u8>,
}

impl Open for Decisions {
    async fn open(_h: &'static Host, config: ChainBytes) -> Result<Self, Fail> {
        config.with(settings::judge)?;
        let settings = config.with(|bytes| bytes.to_vec());
        Ok(Self {
            settings,
            ..Self::default()
        })
    }

    /// DRY_RUN: the bag is one JSON object. No endpoint: the dial is core's.
    fn check(_h: &Host, config: &[u8], _ends: &mut Endpoints<'_>) -> Result<(), Fail> {
        settings::judge(config)
    }

    fn describe(d: &mut Describe<'_>) {
        d.methods(METHODS).schema(settings::SCHEMA);
        d.item_text(tag::D_ROOT_TERM, ROOT_TERM);
        for (id, path, ..) in tail::ROUTES {
            route_item(d, *id, path);
            d.item(tag::D_ROUTE_CALLER, &caller_body(*id));
            // The route's record: every route states it, so none can be mounted unadmitted.
            d.item(crate::route_record::D_ROUTE_ADMISSION, &DECISION.item(*id));
            // Render route refusals in the dialect's envelope; authentication refusals delegate
            // to core so every unverified caller receives its canonical answer.
            d.item(tag::D_REFUSAL_ENVELOPE, &envelope_body(*id));
        }
        // The model listing, at TypeSafe's `GET /v1/models` and at this plane's own prefix, answered by
        // `render` over the members the caller's grant reaches (a listing opens no unit and moves no
        // money). `/v1/models` is also the LLM plane's listing: core arbitrates a path more than one
        // plane lists on by what the caller may see.
        for (id, path) in listing::ROUTES {
            d.item_parts(
                tag::D_ROUTE,
                &[
                    &route_record(id, METHOD_GET, plane::ROUTE_CATALOG),
                    path.as_bytes(),
                ],
            );
            d.item(tag::D_ROUTE_CALLER, &caller_body(id));
            d.item(crate::route_record::D_ROUTE_ADMISSION, &LISTING.item(id));
            d.item(tag::D_REFUSAL_ENVELOPE, &envelope_body(id));
        }
        for dialect in tail::DIALECTS {
            d.item_text(tag::D_DIALECT, dialect);
        }
        d.item_text(tag::D_PROVIDER_SCHEMA, PROVIDER_SCHEMA);
        // Where this plane's members sit in its block: every `models` entry is one member, read by
        // core with its member grammar and served on this plane alone (ROOT-TERM-CUT G4).
        d.upstream_path(MEMBER_PATH);
        // The native outbound credential presentation of each dialect, in core's generic fields:
        // core picks a keyed provider's style from these rows when it states no `auth:` (a 1.5.5
        // provider is migrated, never refused: BUSBAR-9007 otherwise). They stay until core's
        // providers library states that default itself (additive first; STREAM-AUTHSTYLE).
        for dialect in tail::DIALECTS {
            d.item_nested(tag::D_DIALECT_AUTH, |n| {
                n.put_text(rtag::TEXT, dialect)?;
                n.put_text(rtag::TEXT, PRESENT_HEADER)?;
                if *dialect == tail::DIALECTS[tail::DIALECT_GEMINI as usize] {
                    n.put_text(tag::DA_KEY_HEADER, GEMINI_KEY_HEADER)
                } else {
                    Ok(())
                }
            });
        }
        for (class, unit, expected) in tail::BILLABLE_CLASSES {
            class_item(d, class, *unit, *expected);
        }
    }
}

/// Every route of this plane is one decision call: a principal's, judged in core's walk against
/// the key's `allowed_decisions` grant, with a unit (a decision is billed to someone). The plane keeps no
/// state per caller.
pub(crate) const DECISION: crate::route_record::Admission =
    crate::route_record::Admission::walk(ROOT_TERM);

/// The listing route's admission: the members the caller's grant reaches under the same walk kind
/// as a decision call, no unit.
pub(crate) const LISTING: crate::route_record::Admission =
    crate::route_record::Admission::listing(ROOT_TERM);

/// The one root config key this plane owns: core hands the whole `decisions:` block to it, opaque.
/// It is also the walk kind of every route: a key granted `allowed_decisions: [fraud-screen]`
/// reaches that model and no other.
pub(crate) const ROOT_TERM: &str = "decisions";

/// The presentation word of a header-carried key (core's `PRESENT_HEADER`).
const PRESENT_HEADER: &str = "header";

/// The header Gemini's decisions endpoint takes the key in; the other dialects take `Authorization:
/// Bearer` (no key header).
const GEMINI_KEY_HEADER: &str = "x-goog-api-key";

/// Where this plane's members sit in its `decisions:` block (D_UPSTREAM_PATH).
const MEMBER_PATH: &str = "/models/*";

/// The provider keys this plane owns in a `providers:` entry (D_PROVIDER_SCHEMA): none. An attempt
/// reads only core's projection (`Target.dialect`, `.model`, `.base_path`), so the closed empty
/// object admits an entry of core's keys alone. Stating it is what makes core build this image a
/// provider catalog, linked or dropped in alike.
const PROVIDER_SCHEMA: &str = r#"{"type":"object","additionalProperties":false,"properties":{}}"#;

/// `CALLER_HOLDER` of the frozen interface names: a credential holder, verified by core. A decision is
/// billed to someone, so every route admits only a holder.
const CALLER_HOLDER: u32 = 1;

/// One D_ROUTE item: `RouteRec` (route, methods, flags, reserved zero) then the path pattern. Who may
/// call is the route's D_ROUTE_CALLER item ([`caller_body`]), never a credential mask.
fn route_item(d: &mut Describe<'_>, id: u32, path: &str) {
    d.item_parts(
        tag::D_ROUTE,
        &[&route_record(id, METHOD_POST, 0), path.as_bytes()],
    );
}

/// A D_ROUTE item's `RouteRec`: the route, the methods, the flags and a reserved zero.
fn route_record(id: u32, methods: u32, flags: u32) -> [u8; 16] {
    let mut record = [0u8; 16];
    record[..4].copy_from_slice(&id.to_le_bytes());
    record[4..8].copy_from_slice(&methods.to_le_bytes());
    record[8..12].copy_from_slice(&flags.to_le_bytes());
    record
}

/// One D_ROUTE_CALLER item: `RouteCallerRec` (route, caller class).
fn caller_body(id: u32) -> [u8; 8] {
    let mut body = [0u8; 8];
    body[..4].copy_from_slice(&id.to_le_bytes());
    body[4..].copy_from_slice(&CALLER_HOLDER.to_le_bytes());
    body
}

/// One D_REFUSAL_ENVELOPE item: `RouteHeaderRec` (route, reserved zero), no tail.
fn envelope_body(id: u32) -> [u8; 8] {
    let mut body = [0u8; 8];
    body[..4].copy_from_slice(&id.to_le_bytes());
    body
}

/// One D_USAGE_CLASS item:`UsageClassRec` (unit, reserved, expected units) then the class text.
fn class_item(d: &mut Describe<'_>, class: &str, unit: u32, expected: f64) {
    d.item_parts(
        tag::D_USAGE_CLASS,
        &[&class_record(unit, expected), class.as_bytes()],
    );
}

/// A D_USAGE_CLASS item's `UsageClassRec`: the unit, a reserved zero and the expected units.
fn class_record(unit: u32, expected: f64) -> [u8; 16] {
    let mut record = [0u8; 16];
    record[..4].copy_from_slice(&unit.to_le_bytes());
    record[8..].copy_from_slice(&expected.to_le_bytes());
    record
}

impl Plane for Decisions {
    type Session = Session;

    fn request(
        &self,
        _h: &Host,
        req: &PlaneReq<'_>,
        body: Bytes<'_>,
        out: &mut Out<'_>,
    ) -> Result<Session, Fail> {
        let Some((dialect, op)) = driven::route_of(req.route) else {
            return Err(Fail::refused_because(
                refused::R_NOT_FOUND,
                "the request names no route this plane declares",
            ));
        };
        let whole = body.get();
        let mut session = Session {
            dialect,
            ..Session::default()
        };
        // Jev's decision call also takes the spec's form: the JSON request is its first part, and
        // is what the rest of this read judges. A form the plane cannot read as the far end would
        // is a body the spec does not admit: 422, before anything is forwarded.
        if op == ops::OP_SYSTEMONE {
            let types = req
                .headers
                .get()
                .iter()
                .filter(|pair| pair.name.get().eq_ignore_ascii_case(FIELD_CONTENT_TYPE))
                .map(|pair| pair.value.get());
            match multipart::read(types, whole) {
                Ok(form) => session.form = form,
                Err(why) => {
                    respond_local(out, dialect, 422, why)?;
                    return Ok(session);
                }
            }
        }
        let body = session
            .form
            .as_ref()
            .map_or(whole, |form| form.document(whole));
        let refused = match op {
            ops::OP_DECISIONS => decisions::bounded(body, decisions::REQUEST_LIMIT).err(),
            ops::OP_CLASSIFY => match classification::Request::parse(body) {
                Ok(request) => {
                    session.classification = Some(request);
                    None
                }
                Err(why) => Some(why),
            },
            _ => None,
        };
        if let Some(why) = refused {
            respond_local(out, dialect, 400, why)?;
            return Ok(session);
        }
        // The body is read whole once, here: it is valid, what model it names, and where. The
        // Gemini ingress judges its document on the same read: sound, then naming a model.
        let read = driven::read_model(body);
        if op == ops::OP_DECISIONS {
            let missing = matches!(read, Ok(None)).then_some(driven::MISSING_MODEL);
            if let Some(why) = decisions::distinct(read.is_ok(), body).err().or(missing) {
                respond_local(out, dialect, 400, why)?;
                return Ok(session);
            }
        }
        let model = match driven::named_in(&read) {
            Ok(model) => model,
            Err(unrouted) => {
                respond_local(out, dialect, unrouted.status_in(dialect), unrouted.text())?;
                return Ok(session);
            }
        };
        // The one conversation turn a hook is shown, built before anything is answered: the
        // Gemini ingress bounds it, and refuses a request whose turn outgrows the bound.
        let projected = req.flags & plane::RQ_PROJECT != 0;
        if projected {
            let limit = if op == ops::OP_DECISIONS {
                decisions::REQUEST_LIMIT
            } else {
                usize::MAX
            };
            if let Err(why) = bounded_projection(body, limit, &mut session.encoded) {
                respond_local(out, dialect, 400, why)?;
                return Ok(session);
            }
        }
        out.put_pod(tag::FORWARD, &Forward { flags: 0, _r: 0 })?;
        if let Some(model) = model {
            out.put_fact_text(plane::W_MODEL, model)?;
        }
        // Legacy ingress retains its estimates. The Gemini ingress overrides the declared
        // decision/request defaults to zero; its input-token reservation remains host policy.
        for class in [tail::CLASS_DECISION, tail::CLASS_REQUEST] {
            let estimate = UsageRec {
                amount: u64::from(op != ops::OP_DECISIONS),
                scale: 0,
                source: plane::SRC_ESTIMATED,
            };
            out.put_pod_tail(tag::EXPECT, &estimate, class.as_bytes())?;
        }
        if projected {
            project(out, model, body, &session.encoded)?;
            session.encoded.clear();
        }
        session.caller = driven::relayed_fields(
            req.headers
                .get()
                .iter()
                .map(|pair| (pair.name.get().as_bytes(), pair.value.get())),
        );
        // The model's place is kept in the whole body: in a form, past the request part's start.
        let offset = session.form.as_ref().map_or(0, |form| form.request.start);
        (session.named, session.model_at) = read
            .ok()
            .flatten()
            .map(|(model, at)| (model, shifted(at, offset)))
            .unzip();
        session.body.extend_from_slice(whole);
        Ok(session)
    }

    fn upstream(
        &self,
        _h: &Host,
        s: &mut Session,
        target: &Target<'_>,
        out: &mut Out<'_>,
    ) -> Result<(), Fail> {
        // A dialect no claim of this plane names is declined, never dialled at another dialect's path.
        let Some((dialect, request)) = driven::dialect_of(target.dialect.get())
            .and_then(|d| driven::attempt_request(d).map(|r| (d, r)))
        else {
            return decline(out);
        };
        // Busbar's classify route writes each member's own request (jev, nanojev, OpenAI); every
        // other route reaches only the members its pair rule names.
        let admitted = if s.classification.is_some() {
            classify_reaches(dialect)
        } else {
            supported_pair(s.dialect, dialect)
        };
        if !admitted {
            s.invalid = Some("unsupported Decisions ingress and target profile");
            return decline(out);
        }
        s.encoded.clear();
        if dialect == tail::DIALECT_GEMINI {
            let translated = decisions::Request::parse(&s.body)
                .and_then(|request| gemini::encode(&request, target.model.get(), &mut s.encoded));
            if let Err(why) = translated {
                s.encoded.clear();
                s.invalid = Some(why);
                return decline(out);
            }
        }
        s.invalid = None;
        // A new attempt starts a new far-end answer.
        s.far_dialect = dialect;
        s.reading = FarEndReading::for_dialect(dialect);
        s.status = None;
        s.classified.clear();
        s.overflow = false;
        s.retry_after.clear();

        // The path is the member's base and the claim's target, written as the one record's two parts.
        let base = target.base_path.get().trim_end_matches('/');
        out.put_text(rtag::H_METHOD, request.verb)?;
        out.put_parts(rtag::H_PATH, &[base.as_bytes(), request.target.as_bytes()])?;
        for (name, value) in request.fields {
            // A form goes on under the caller's own document type: its boundary is the form's.
            let value = match &s.form {
                Some(form) if name == FIELD_CONTENT_TYPE => form.content_type.as_slice(),
                _ => value,
            };
            out.put_pair(rtag::PAIR, name, value)?;
        }
        for (name, value) in s.caller.iter() {
            if let Ok(name) = core::str::from_utf8(name) {
                out.put_pair(rtag::PAIR, name, value)?;
            }
        }
        let upstream = target.model.get();
        let upstream = (!upstream.is_empty()).then_some(upstream);
        let sent: &[u8] = match (&s.classification, upstream) {
            _ if dialect == tail::DIALECT_GEMINI => &s.encoded,
            (Some(request), _) => {
                request.provider_body(dialect, upstream, &mut s.encoded);
                &s.encoded
            }
            (None, Some(upstream))
                if driven::spliced_kept(
                    &s.body,
                    s.named.as_ref().zip(s.model_at),
                    upstream,
                    &mut s.encoded,
                ) =>
            {
                &s.encoded
            }
            (None, _) => &s.body,
        };
        out.put(tag::UP_BODY, sent)?;
        Ok(())
    }

    fn piece(
        &self,
        h: &Host,
        s: &mut Session,
        from: u32,
        exchange: u32,
        flags: u32,
        bytes: Bytes<'_>,
        out: &mut Out<'_>,
    ) -> Result<(), Fail> {
        let bytes = bytes.get();
        match from {
            plane::FROM_UPSTREAM if exchange == 0 => self.far_end(h, s, flags, bytes, out),
            // Core exhausted its candidates: its refusal, in this dialect's envelope.
            plane::FROM_CORE if flags & plane::P_EXHAUSTED != 0 => {
                if let Some(why) = s.invalid {
                    return respond_local(out, s.dialect, 400, why);
                }
                let (status, text) = refusal_of(bytes)?;
                respond_local(out, s.dialect, status, text)
            }
            _ => Ok(()),
        }
    }

    /// The request is over. Usage was stated with the answer's last piece; nothing is owed.
    fn end(&self, _h: &Host, _s: Session, _out: &mut Out<'_>) -> Result<(), Fail> {
        Ok(())
    }

    /// A hook's REWRITE: the request-stage hook's document replaces the request wholesale
    /// ([`driven::rewritten_read`]). A rewrite naming another model is never a switch of provider.
    fn rewrite(
        &self,
        h: &Host,
        s: &mut Session,
        conversation: Bytes<'_>,
        _out: &mut Out<'_>,
    ) -> Result<(), Fail> {
        let routed = match &s.named {
            Some(ModelRead::Text(name)) => name.as_str(),
            _ => "",
        };
        let mut scratch = doc::Scratch::default();
        // In a form, the hook's document is the request part's: the image parts stay as sent.
        let document = s
            .form
            .as_ref()
            .map_or(&s.body[..], |form| form.document(&s.body));
        match driven::rewritten_read(
            document,
            s.named.as_ref(),
            conversation.get(),
            routed,
            &mut scratch,
        ) {
            Ok(Some(driven::Rewrite::Replaced)) => {
                if s.dialect == tail::DIALECT_GEMINI {
                    decisions::document(&scratch.out, decisions::REQUEST_LIMIT)
                        .map_err(|why| Fail::refused_because(refused::R_INVALID, why))?;
                }
                let offset = match &mut s.form {
                    Some(form) => {
                        if !form.replace_request(&mut s.body, &scratch.out) {
                            return Err(Fail::refused_because(
                                refused::R_INVALID,
                                multipart::REWRITE_SPLITS,
                            ));
                        }
                        form.request.start
                    }
                    None => {
                        s.body.clear();
                        s.body.extend_from_slice(&scratch.out);
                        0
                    }
                };
                // The rewrite keeps the caller's `model` and moves it: its place is read again.
                s.model_at = driven::read_model(&scratch.out)
                    .ok()
                    .flatten()
                    .map(|(_, at)| shifted(at, offset));
                Ok(())
            }
            Ok(Some(driven::Rewrite::Unchanged)) => Ok(()),
            Ok(None) => Err(Fail::refused_because(
                refused::R_INVALID,
                "the rewrite names no document this plane can apply",
            )),
            Err(driven::NotApplied::Model(other)) => {
                let cut = other
                    .named
                    .char_indices()
                    .nth(64)
                    .map_or(other.named.len(), |(at, _)| at);
                cold::rewrite_names_another_model(h, &other.named[..cut]);
                Err(Fail::refused_because(
                    refused::R_INVALID,
                    "a rewrite may not name another model than the request's",
                ))
            }
            Err(driven::NotApplied::Fault) => Err(Fail::refused_because(
                refused::R_INVALID,
                "request rewrite could not be applied",
            )),
        }
    }

    /// RENDER_REFUSAL: authentication stays core's; other refusals use the route's dialect.
    /// RENDER_CATALOG: the model listing, in the jev dialect's `ModelMetadataList` shape.
    fn render(
        &self,
        _h: &Host,
        req: &PlaneReq<'_>,
        what: u32,
        arg: Bytes<'_>,
        out: &mut Out<'_>,
    ) -> Result<(), Fail> {
        if what == plane::RENDER_CATALOG {
            return self.render_listing(arg.get(), out);
        }
        if what != plane::RENDER_REFUSAL {
            return Err(Fail::unsupported());
        }
        let (status, text) = refusal_of(arg.get())?;
        if status == 401 {
            // Core owns the unverified answer's bytes and WWW-Authenticate challenge. Declining
            // rendering retains that answer instead of replacing it with a vendor envelope.
            return Err(Fail::unsupported());
        }
        let dialect = driven::dialect_at(req.path.get()).unwrap_or(tail::DIALECT_JEV);
        respond_local(out, dialect, status, text)
    }
}

impl Decisions {
    /// One FROM_UPSTREAM piece of exchange 0: its head, a body piece, its end or its failure.
    fn far_end(
        &self,
        h: &Host,
        s: &mut Session,
        flags: u32,
        bytes: &[u8],
        out: &mut Out<'_>,
    ) -> Result<(), Fail> {
        if flags & plane::P_HEAD != 0 {
            let head = Head::of(bytes)?;
            s.status = Some(head.status);
            if s.far_dialect == tail::DIALECT_GEMINI {
                if let Some(retry_after) = head.retry_after {
                    s.retry_after.extend_from_slice(retry_after);
                }
            }
            // A non-success is the far end's own answer, relayed whole: no retry, no failover.
            if let Some(class) = failure_class(head.status) {
                let attempt = AttemptRec {
                    verdict: plane::ATT_RELAY,
                    class,
                    retry_after_s: head.retry_after_s,
                };
                out.put_pod_tail(tag::ATTEMPT, &attempt, b"")?;
            }
            if s.classification.is_none() && s.far_dialect != tail::DIALECT_GEMINI {
                out.put_pod(
                    tag::RESPOND,
                    &Respond {
                        status: head.status,
                        flags: 0,
                    },
                )?;
                if let Some(content_type) = head.content_type {
                    out.put_pair(rtag::PAIR, FIELD_CONTENT_TYPE, content_type)?;
                }
                // OpenAI's wait reaches the caller with OpenAI's answer.
                if s.far_dialect == tail::DIALECT_OPENAI {
                    if let Some(wait) = head.retry_after {
                        out.put_pair(rtag::PAIR, crate::codec::FIELD_RETRY_AFTER, wait)?;
                    }
                }
            }
            return Ok(());
        }
        if flags & plane::P_BODY != 0 {
            s.reading.piece(bytes);
            if s.classification.is_some() || s.far_dialect == tail::DIALECT_GEMINI {
                if !s.overflow {
                    let limit = if s.far_dialect == tail::DIALECT_GEMINI {
                        decisions::REPLY_LIMIT
                    } else {
                        classification::MAX_BYTES
                    };
                    if s.classified.len().saturating_add(bytes.len()) > limit {
                        s.overflow = true;
                        s.classified.clear();
                    } else {
                        s.classified.extend_from_slice(bytes);
                    }
                }
            } else if !bytes.is_empty() {
                out.put(tag::BODY, bytes)?;
            }
        }
        let cut = flags & plane::P_ERROR != 0;
        if flags & plane::P_END != 0 || cut {
            self.finish(h, s, cut, out)?;
        }
        Ok(())
    }

    /// The far end's answer is over (or cut): the client's last record and the usage it bills.
    fn finish(&self, h: &Host, s: &mut Session, cut: bool, out: &mut Out<'_>) -> Result<(), Fail> {
        let mut unreadable = None;
        let counts = if cut {
            s.reading.cut(s.status)
        } else {
            match s.reading.counts(s.status) {
                Ok(counts) => counts,
                Err(UnreadableUsage(pointer)) => {
                    unreadable = Some(pointer);
                    s.reading.floored(s.status)
                }
            }
        };
        if !cut {
            if s.far_dialect == tail::DIALECT_GEMINI {
                self.gemini_reply(s, out)?;
            }
            if let Some(request) = &s.classification {
                s.encoded.clear();
                let normalized = if !s.overflow && s.reading.success(s.status) {
                    request.normalize(&s.classified, s.far_dialect, &mut s.encoded)
                } else {
                    Err("classifier unavailable")
                };
                let status = if normalized.is_ok() {
                    200
                } else {
                    s.encoded.clear();
                    s.encoded
                        .extend_from_slice(crate::codec::CLASSIFICATION_UNAVAILABLE);
                    502
                };
                out.put_pod(tag::RESPOND, &Respond { status, flags: 0 })?;
                out.put_pair(rtag::PAIR, FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)?;
                out.put(tag::BODY, &s.encoded)?;
            }
            out.put(tag::END, &[])?;
        }
        for units in counts.into_iter().flatten() {
            let (class, ..) = tail::BILLABLE_CLASSES[units.class as usize];
            let (amount, scale, source) = match units.source {
                Source::Reported => (units.amount, 0, plane::SRC_REPORTED),
                Source::ReportedMicros => (units.amount, 6, plane::SRC_REPORTED),
                Source::Floor => (units.amount, 0, plane::SRC_FLOOR),
            };
            let usage = UsageRec {
                amount,
                scale,
                source,
            };
            out.put_pod_tail(tag::USAGE, &usage, class.as_bytes())?;
        }
        if let Some(pointer) = unreadable {
            self.unreadable_count(h, s, pointer, out)?;
        }
        Ok(())
    }

    /// A present unreadable count: warned once per instance and member, and the audit row that says the
    /// count was refused (never replaced by a floor) or absent (the floor of one decision bills).
    fn unreadable_count(
        &self,
        h: &Host,
        s: &Session,
        pointer: &'static str,
        out: &mut Out<'_>,
    ) -> Result<(), Fail> {
        let refused = s.reading.success(s.status)
            && (s.reading.refused_count() || s.far_dialect == tail::DIALECT_GEMINI);
        let consequence = if s.reading.native() {
            "unknown or inconsistent native token usage remains unknown; no floor is substituted"
        } else if refused {
            "a present unreadable count is refused, never replaced by a floor"
        } else {
            "no count is present, so the success bills the plane's floor of one decision"
        };
        let first = self.first_unreadable(s.far_dialect, pointer);
        let at = if first { level::WARN } else { level::DEBUG };
        cold::unreadable_count(h, at, pointer, consequence, refused, out)
    }

    fn gemini_reply(&self, s: &mut Session, out: &mut Out<'_>) -> Result<(), Fail> {
        s.encoded.clear();
        let status = s.status.unwrap_or(502);
        let result = if s.overflow {
            Err("provider decision response exceeds byte limit")
        } else if (200..300).contains(&status) {
            decisions::Request::parse(&s.body).and_then(|request| {
                // The one model an attempt at this dialect is encoded for.
                gemini::normalize(&request, gemini::MODEL, &s.classified, &mut s.encoded)
            })
        } else {
            decisions::document(&s.classified, decisions::REPLY_LIMIT).and_then(|()| {
                let error = decisions::member(&s.classified, "error")?;
                if doc::distinct_keys(error).is_none() {
                    return Err("invalid provider error envelope");
                }
                decisions::string(decisions::member(error, "message")?, false)
            })
        };
        if let Err(why) = result {
            // END belongs to finish, so render just this bounded error body here.
            s.encoded.clear();
            driven::refusal_body(s.dialect, 502, why, &mut |piece| {
                s.encoded.extend_from_slice(piece)
            });
            out.put_pod(
                tag::RESPOND,
                &Respond {
                    status: 502,
                    flags: 0,
                },
            )?;
            out.put_pair(rtag::PAIR, FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)?;
            out.put(tag::BODY, &s.encoded)?;
        } else {
            out.put_pod(tag::RESPOND, &Respond { status, flags: 0 })?;
            out.put_pair(rtag::PAIR, FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)?;
            if !s.retry_after.is_empty() {
                out.put_pair(rtag::PAIR, "retry-after", &s.retry_after)?;
            }
            out.put(
                tag::BODY,
                if (200..300).contains(&status) {
                    &s.encoded
                } else {
                    &s.classified
                },
            )?;
        }
        Ok(())
    }
}

/// `at`, a place in a form's request part, as a place in the whole body (`offset`: the part's start).
const fn shifted(at: At, offset: usize) -> At {
    At {
        start: at.start + offset,
        end: at.end + offset,
    }
}

/// Whether a request that arrived on `ingress` may go to a member of dialect `target`: the
/// OpenAI Decisions wire (route 4, tagged Gemini) goes to a Gemini member (translated) or an OpenAI
/// one (relayed), and nothing else does. A legacy ingress (`/v1/systemone`, `/api/evaluate`) is
/// relayed with only `model` spliced, so it reaches a member of its own dialect alone: a jev body
/// is no NanoJev request and the plane translates neither way (the pair table,
/// `plane-decisions-plugin/tests/vendor_spec/xdialect/cells.tsv`). The legacy keyed ingress keeps
/// its preselection Jev estimate, so it has no Gemini adapter until the host can select an
/// admission estimate per profile.
fn supported_pair(ingress: u32, target: u32) -> bool {
    let wire = |d| d == tail::DIALECT_GEMINI || d == tail::DIALECT_OPENAI;
    if wire(ingress) {
        wire(target)
    } else {
        ingress == target
    }
}

/// Whether the classify route may go to a member of dialect `target`: the adapter writes a jev,
/// a nanojev and an OpenAI request ([`classification::Request::provider_body`]) and reads each
/// answer; it writes no Gemini request.
fn classify_reaches(target: u32) -> bool {
    matches!(
        target,
        tail::DIALECT_JEV | tail::DIALECT_NANOJEV | tail::DIALECT_OPENAI
    )
}

/// The far end's head: its status, its document type and the wait it asked for.
struct Head<'a> {
    status: u32,
    content_type: Option<&'a [u8]>,
    retry_after_s: u64,
    retry_after: Option<&'a [u8]>,
}

impl<'a> Head<'a> {
    /// Read a FROM_UPSTREAM P_HEAD: H_STATUS, then PAIR* (and core's generic facts, skipped).
    fn of(bytes: &'a [u8]) -> Result<Self, Fail> {
        let mut head = Head {
            status: 0,
            content_type: None,
            retry_after_s: 0,
            retry_after: None,
        };
        for record in Records::new(bytes) {
            let record = record?;
            match record.tag {
                rtag::H_STATUS => head.status = record.pod::<U32Rec>()?.value,
                rtag::PAIR => {
                    let (name, value) = record.pair()?;
                    if name.eq_ignore_ascii_case(FIELD_CONTENT_TYPE) {
                        head.content_type = Some(value);
                    } else if name.eq_ignore_ascii_case(crate::codec::FIELD_RETRY_AFTER) {
                        head.retry_after = (value.len() <= 128).then_some(value);
                        head.retry_after_s = core::str::from_utf8(value)
                            .ok()
                            .and_then(|v| v.trim().parse().ok())
                            .unwrap_or(0);
                    }
                }
                _ => {}
            }
        }
        if head.status == 0 {
            return Err(Fail::failed_because(
                failed::F_PROTOCOL,
                "the far end's head states no status",
            ));
        }
        Ok(head)
    }
}

/// The failure class (`FC_*`) of a non-success status, where it is one.
fn failure_class(status: u32) -> Option<u32> {
    match status {
        0..=399 => None,
        401 | 403 => Some(plane::FC_AUTH),
        402 => Some(plane::FC_BILLING),
        429 => Some(plane::FC_RATE_LIMIT),
        400..=499 => Some(plane::FC_CLIENT),
        503 => Some(plane::FC_OVERLOADED),
        504 => Some(plane::FC_TIMEOUT),
        _ => Some(plane::FC_SERVER),
    }
}

/// ATTEMPT(ATT_DECLINE) alone: this member speaks a dialect the plane does not, so core's walk moves on.
fn decline(out: &mut Out<'_>) -> Result<(), Fail> {
    let attempt = AttemptRec {
        verdict: plane::ATT_DECLINE,
        class: plane::FC_PROTOCOL,
        retry_after_s: 0,
    };
    out.put_pod_tail(tag::ATTEMPT, &attempt, FOREIGN_DIALECT.as_bytes())?;
    Ok(())
}

/// The status and text of the one REFUSAL record core handed over (render's arg, or P_EXHAUSTED's).
fn refusal_of(bytes: &[u8]) -> Result<(u16, &str), Fail> {
    for record in Records::new(bytes) {
        let record = record?;
        if record.tag == tag::REFUSAL {
            let (head, text) = record.pod_tail::<RefusalRec>()?;
            let text = core::str::from_utf8(text).map_err(|_| {
                Fail::refused_because(refused::R_INVALID, "a refusal's text is not UTF-8")
            })?;
            return Ok((u16::try_from(head.status).unwrap_or(500), text));
        }
    }
    Err(Fail::refused_because(
        refused::R_INVALID,
        "no REFUSAL record to render",
    ))
}

/// RQ_PROJECT: the PJ_* facts and the one CONVERSATION `turn` ([`bounded_projection`]).
/// The plane reads nothing of the content for itself: no fact is minted from it.
fn project(out: &mut Out<'_>, model: Option<&str>, body: &[u8], turn: &[u8]) -> Result<(), Fail> {
    if let Some(model) = model {
        out.put_fact_text(fact::PJ_MODEL, model)?;
    }
    out.put_fact(fact::PJ_TOTAL_CHARS, driven::chars_of(body) as u64)?;
    out.put_fact(fact::PJ_MESSAGE_COUNT, 1)?;
    out.put_fact(fact::PJ_TOOL_COUNT, 0)?;
    out.put_fact(fact::PJ_STREAM, 0)?;
    out.put_fact(fact::PJ_TEXT_COMPLETE, 1)?;
    out.put(rtag::CONVERSATION, turn)?;
    Ok(())
}

/// The one turn of a projected request, in `bytes`: the request document as the caller's text,
/// refused where it would outgrow `limit`.
fn bounded_projection(body: &[u8], limit: usize, bytes: &mut Vec<u8>) -> decisions::Result<()> {
    bytes.reserve(body.len().min(limit) + 48);
    let mut out = decisions::Output::new(bytes, limit);
    out.raw(br#"{"messages":[{"role":"user","content":"#);
    out.quoted(|put| put(body));
    out.raw(b"}]}");
    out.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use busbar_plugin_abi::records::Reply;

    fn word(body: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(body[at * 4..at * 4 + 4].try_into().unwrap())
    }

    #[test]
    fn a_route_is_its_record_then_its_path() {
        let mut body = route_record(2, METHOD_POST, 0).to_vec();
        body.extend_from_slice(b"/api/evaluate");
        assert_eq!(word(&body, 0), 2);
        assert_eq!(word(&body, 1), METHOD_POST);
        assert_eq!(word(&body, 2), 0);
        assert_eq!(word(&body, 3), 0);
        assert_eq!(&body[16..], b"/api/evaluate");
    }

    #[test]
    fn a_class_is_its_unit_its_default_and_its_text() {
        let mut body = class_record(plane::UNIT_COUNT, 1.0).to_vec();
        body.extend_from_slice(b"decision");
        assert_eq!(word(&body, 0), plane::UNIT_COUNT);
        assert_eq!(f64::from_le_bytes(body[8..16].try_into().unwrap()), 1.0);
        assert_eq!(&body[16..], b"decision");
        let tokens = class_record(plane::UNIT_TOKENS, f64::NAN);
        assert!(f64::from_le_bytes(tokens[8..16].try_into().unwrap()).is_nan());
    }

    #[test]
    fn every_route_names_a_dialect_and_an_op_class_it_serves() {
        for (id, path, dialect, op) in tail::ROUTES {
            assert_eq!(driven::route_of(*id), Some((*dialect, *op)));
            assert!(path.starts_with('/'));
            assert!((*dialect as usize) < tail::DIALECTS.len());
        }
        assert_eq!(driven::route_of(0), None);
    }

    #[test]
    fn gemini_ingress_and_target_are_explicitly_paired() {
        assert!(supported_pair(tail::DIALECT_GEMINI, tail::DIALECT_GEMINI));
        for legacy in [tail::DIALECT_JEV, tail::DIALECT_NANOJEV] {
            assert!(!supported_pair(legacy, tail::DIALECT_GEMINI));
            assert!(!supported_pair(tail::DIALECT_GEMINI, legacy));
            assert!(supported_pair(legacy, legacy));
        }
    }

    /// A legacy ingress reaches only a member of its own dialect (card XD-3, design flag 6): the
    /// plane relays its body with only `model` spliced, and a jev body (TypeSafe OpenAPI 0.2.0
    /// `SystemOneRequest`, `{model, state, questions}`) is no NanoJev request (NanoJev d087a108
    /// `validate_request`: exactly `{"states": [...]}`), nor the other way round. The pair is
    /// declined, nothing is dialled, and the caller reads 400 in its own envelope.
    #[test]
    fn a_legacy_ingress_reaches_no_member_of_the_other_legacy_dialect() {
        assert!(!supported_pair(tail::DIALECT_JEV, tail::DIALECT_NANOJEV));
        assert!(!supported_pair(tail::DIALECT_NANOJEV, tail::DIALECT_JEV));
    }

    /// The classify route writes a jev, a nanojev and an OpenAI request, and no Gemini one.
    #[test]
    fn classify_reaches_the_members_it_writes_a_request_for() {
        for served in [
            tail::DIALECT_JEV,
            tail::DIALECT_NANOJEV,
            tail::DIALECT_OPENAI,
        ] {
            assert!(classify_reaches(served));
        }
        assert!(!classify_reaches(tail::DIALECT_GEMINI));
    }

    /// The OpenAI Decisions wire (route 4) reaches an `openai-decisions` member (relayed) as it
    /// reaches a Gemini one (translated); `/v1/systemone` and `/api/evaluate` reach neither.
    #[test]
    fn the_openai_decisions_wire_alone_reaches_an_openai_decisions_member() {
        let openai = driven::dialect_of("openai-decisions").expect("openai-decisions is a dialect");
        let (ingress, _) = driven::route_of(4).expect("route 4 is OpenAI's wire");
        assert!(supported_pair(ingress, openai));
        assert!(supported_pair(ingress, tail::DIALECT_GEMINI));
        for legacy in [tail::DIALECT_JEV, tail::DIALECT_NANOJEV] {
            assert!(!supported_pair(legacy, openai));
            assert!(!supported_pair(openai, legacy));
            assert!(!supported_pair(ingress, legacy));
        }
    }

    #[test]
    fn gemini_projection_is_bounded_after_json_escaping() {
        let mut bytes = Vec::new();
        bounded_projection(br#"{"input":"a\"b"}"#, decisions::REQUEST_LIMIT, &mut bytes).unwrap();
        assert_eq!(
            bytes,
            br#"{"messages":[{"role":"user","content":"{\"input\":\"a\\\"b\"}"}]}"#
        );
        let body = format!(r#"{{"input":"{}"}}"#, "\\\\".repeat(8 * 1024 * 1024));
        assert!(body.len() < decisions::REQUEST_LIMIT);
        assert!(bounded_projection(body.as_bytes(), decisions::REQUEST_LIMIT, &mut bytes).is_err());
        assert!(bytes.is_empty());
        // The legacy ingress states no bound: the same turn, whatever its size.
        assert!(bounded_projection(body.as_bytes(), usize::MAX, &mut bytes).is_ok());
        assert!(bytes.len() > decisions::REQUEST_LIMIT);
    }

    #[test]
    fn route_ids_are_unique_and_nonzero() {
        let mut ids: Vec<u32> = tail::ROUTES.iter().map(|r| r.0).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), tail::ROUTES.len());
        assert!(!ids.contains(&0));
    }

    #[test]
    fn the_far_ends_head_is_read_for_status_type_and_wait() {
        let mut head = Reply::new();
        head.put_pod(rtag::H_STATUS, &U32Rec { value: 429, _r: 0 })
            .unwrap();
        head.put_pair(rtag::PAIR, "Content-Type", b"application/json")
            .unwrap();
        head.put_pair(rtag::PAIR, "retry-after", b"7").unwrap();
        let read = Head::of(head.as_bytes()).unwrap();
        assert_eq!(read.status, 429);
        assert_eq!(read.content_type, Some(&b"application/json"[..]));
        assert_eq!(read.retry_after_s, 7);
    }

    #[test]
    fn a_head_without_a_status_is_a_protocol_failure() {
        let mut head = Reply::new();
        head.put_pair(rtag::PAIR, "content-type", b"x").unwrap();
        assert!(Head::of(head.as_bytes()).is_err());
    }

    #[test]
    fn only_a_non_success_has_a_failure_class() {
        assert_eq!(failure_class(200), None);
        assert_eq!(failure_class(302), None);
        assert_eq!(failure_class(401), Some(plane::FC_AUTH));
        assert_eq!(failure_class(402), Some(plane::FC_BILLING));
        assert_eq!(failure_class(422), Some(plane::FC_CLIENT));
        assert_eq!(failure_class(429), Some(plane::FC_RATE_LIMIT));
        assert_eq!(failure_class(500), Some(plane::FC_SERVER));
        assert_eq!(failure_class(503), Some(plane::FC_OVERLOADED));
        assert_eq!(failure_class(504), Some(plane::FC_TIMEOUT));
    }

    #[test]
    fn a_refusal_record_is_read_for_its_status_and_words() {
        let mut arg = Reply::new();
        arg.put_pod_tail(
            tag::REFUSAL,
            &RefusalRec {
                status: 429,
                code: refused::R_RATE_LIMITED,
            },
            b"slow down",
        )
        .unwrap();
        assert_eq!(refusal_of(arg.as_bytes()).unwrap(), (429, "slow down"));
        assert!(refusal_of(&[]).is_err());
    }
}
