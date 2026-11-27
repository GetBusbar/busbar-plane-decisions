// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The decisions plane's `Open` and `Plane` impls (IF §8.6): routes, dialects and classes in `describe`,
//! the request read for its model, the one upstream decision call, the far end's answer relayed and its
//! usage stated, a hook's rewrite and the sessionless refusal.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Mutex;

use busbar_plugin_abi::fail::{fact, failed, refused, Fail};
use busbar_plugin_abi::host::{level, Host};
use busbar_plugin_abi::need::ChainBytes;
use busbar_plugin_abi::plane::{
    self, tag, AttemptRec, Forward, PlaneReq, RefusalRec, Respond, Target,
};
use busbar_plugin_abi::plugin::{Describe, Endpoints, Open};
use busbar_plugin_abi::records::{tag as rtag, Out, Records, Reply, U32Rec, Writer};
use busbar_plugin_abi::types::Bytes;
use busbar_plugin_abi::Plane;

use crate::codec::{CONTENT_TYPE_JSON, FIELD_CONTENT_TYPE};
use crate::cold::{self, respond_local};
use crate::dialect::HEAD_READ;
use crate::doc;
use crate::driven::{self, tail, FarEndReading, RelayedFields, Source, UnreadableUsage};
use crate::ir::answer::Answer;
use crate::ir::request::{self, At, ModelRead};
use crate::ir::{classify, decision};
use crate::ledger;
use crate::listing;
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

/// An opened instance retains its catalog settings and the usage warnings it has issued.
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
        let mut names = Vec::new();
        for record in Records::new(arg) {
            let record = record?;
            if record.tag == tag::CAT_MEMBER {
                names.push(record.text()?);
            }
        }
        out.put_pod(
            tag::RESPOND,
            &Respond {
                status: 200,
                flags: 0,
            },
        )?;
        out.put_pair(rtag::PAIR, FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)?;
        if listing::write_body(out, &self.settings, &names).is_err() {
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
    /// The route's dialect ([`crate::dialect::DIALECTS`] index): the envelope of this plane's own
    /// refusals.
    dialect: u32,
    /// The classification request, on the classification route.
    classification: Option<classify::Request>,
    /// The request body, as the caller sent it (or as a hook's rewrite left it).
    body: Vec<u8>,
    /// Jev's `multipart/form-data` request: the caller's document type and where the JSON request
    /// part sits in `body`. `None`: `body` is the JSON request itself.
    form: Option<crate::dialect::Form>,
    /// The top-level `model` the caller named, as the one read of the body found it.
    named: Option<ModelRead>,
    /// Where that `model`'s value sits in `body`: the place an attempt splices the member's model.
    model_at: Option<At>,
    /// The caller's fields the far end receives, kept from `request` for every attempt.
    caller: RelayedFields,
    /// The dialect of the member this attempt goes to.
    far_dialect: u32,
    /// How that dialect's answer reaches the caller: relayed, or read whole and rendered.
    far_answer: Answer,
    /// The far end's answer, read as it is relayed (a new one per attempt).
    reading: FarEndReading,
    /// The far end's status, read off its head; the request fee is judged on it.
    status: Option<u32>,
    /// Far-end reply buffered for classifier normalization or translation at the end.
    classified: Vec<u8>,
    /// The reply exceeded [`classify::MAX_BYTES`] for a classifier or [`decision::REPLY_LIMIT`]
    /// for another translated reply.
    overflow: bool,
    /// Reusable encoding buffer for projections, translations, and the native replacement model.
    encoded: Vec<u8>,
    /// The latest known local decline, until one upstream request is prepared.
    candidate_preparation: CandidatePreparation,
    /// Native retry advice retained until the bounded response has been validated.
    retry_after: Vec<u8>,
    /// Status-specific fields retained until the translated provider reply has been validated.
    status_fields: StatusFields,
}

/// Retained response fields share the SDK size cap for the upstream head.
#[derive(Default)]
struct StatusFields(Reply);

impl std::fmt::Debug for StatusFields {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StatusFields")
            .field("bytes", &self.0.len())
            .finish()
    }
}

#[derive(Debug, Default)]
enum CandidatePreparation {
    #[default]
    Pending,
    Declined(&'static str),
    Prepared,
}

impl CandidatePreparation {
    fn record_decline(&mut self, why: &'static str) {
        if !matches!(self, Self::Prepared) {
            *self = Self::Declined(why);
        }
    }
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
        for (id, path, ..) in crate::dialect::ROUTES {
            route_item(d, *id, path);
            d.item(tag::D_ROUTE_CALLER, &caller_body(*id));
            // The route's record: every route states it, so none can be mounted unadmitted.
            d.item(crate::route_record::D_ROUTE_ADMISSION, &DECISION.item(*id));
            // Every refusal on the route is rendered in its dialect's error envelope, core's 401 to
            // an unverified caller included (D311; TypeSafe OpenAPI 0.2.0: `authentication_error`).
            // Core keeps the status, the challenge and the words, so every unverified caller of the
            // route still receives one identical answer.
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
        for word in crate::dialect::DIALECTS {
            d.item_text(tag::D_PROVIDER_PROTOCOL, word);
        }
        // The default outbound binding of a keyed member per protocol word: core binds the style and
        // settings opaquely when a provider entry states a key and no `auth:` (the plane never sees the key).
        for (index, word) in (0u32..).zip(crate::dialect::DIALECTS) {
            let (style, settings) = crate::dialect::protocol_auth(index, word);
            d.item_nested(tag::D_PROTOCOL_AUTH, |n| {
                n.put_text(rtag::TEXT, word)?;
                n.put_text(rtag::TEXT, style)?;
                n.put_text(rtag::TEXT, &settings)
            });
        }
        d.item_text(tag::D_PROVIDER_SCHEMA, PROVIDER_SCHEMA);
        // Where this plane's members sit in its block: every `models` entry is one member, read by
        // core with its member grammar and served on this plane alone (ROOT-TERM-CUT G4).
        d.upstream_path(MEMBER_PATH);
        // The words core publishes its series under and names its members by. No member-set path: no member
        // set sits in the `decisions:` block.
        for &(slot, word) in METRIC_WORDS {
            d.item_nested(D_METRIC_LABEL, |n| {
                n.put_text(ML_SLOT, slot)?;
                n.put_text(ML_WORD, word)
            });
        }
        // The things it counts (generic D_LEDGER, SDK rc.2), every one PRICE-REQUIRED (flags 0, fail closed: a
        // lane whose rate card leaves one unpriced is refused at config apply): the classes, then the micro-unit
        // things a fractional count is stated in.
        let micros = tail::BILLABLE_CLASSES
            .iter()
            .filter_map(|(_, micros)| *micros);
        for thing in tail::BILLABLE_CLASSES
            .iter()
            .map(|(class, _)| *class)
            .chain(micros)
        {
            d.item(ledger::D_LEDGER, &ledger::decl_body(thing, 0));
        }
        d.item(ledger::D_LEDGER_SUM, &tokens_sum_item());
        // D_REWRITE_KEY (SECURITY, PT2b F13G): a hook's REWRITE is read for its `messages` alone
        // (`driven::rewrite_document`); core hands this plane no REWRITE carrying any other key.
        plane::rewrite_key(d, "messages");
        for name in HEAD_READ {
            plane::head_read(d, name);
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

/// Where this plane's members sit in its `decisions:` block (D_UPSTREAM_PATH).
const MEMBER_PATH: &str = "/models/*";

/// `D_METRIC_LABEL` (plane kind, 1.6 growth, describe): one metric word the plane owns; nested `ML_SLOT` then
/// `ML_WORD`. The pinned SDK does not expose these tags yet, so they are stated raw.
const D_METRIC_LABEL: u16 = 0x01B6;
/// `ML_SLOT`: the slot core names (TEXT).
const ML_SLOT: u16 = 0x01B7;
/// `ML_WORD`: the plane's word for it (TEXT).
const ML_WORD: u16 = 0x01B8;

/// The `(slot, word)` pairs this plane states: the label keys core publishes a member set and a member under,
/// and the nouns it speaks its members in. The plane has no member sets of its own (its settings refuse a
/// `pools` key), so it states no member-set noun.
const METRIC_WORDS: &[(&str, &str)] = &[
    ("member_set_label", "pool"),
    ("member_label", "model"),
    ("noun.member", "model"),
    ("noun.members", "models"),
];

/// The provider keys this plane owns in a `providers:` entry (D_PROVIDER_SCHEMA): none. An attempt
/// reads only core's projection (`Target.protocol`, `.member`, `.base_path`), so the closed empty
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

/// The body of the `D_LEDGER_SUM` item: [`tail::TOKENS_SUM`] over exactly [`tail::TOKEN_CLASSES`], in the old
/// D_UNIT_SUM grammar (the engine's `unit_sum` writer until the re-pin names its ledger successor).
fn tokens_sum_item() -> Vec<u8> {
    busbar_plugin_abi::unit_sum::body(tail::TOKENS_SUM, &tail::TOKEN_CLASSES)
        .expect("each text fits one length byte")
}

/// The answer's ledger (SDK rc.2, additive per answer; the far end's answer is read and stated once per
/// request, so each row is the whole count). A whole count is one LEDGER row under its class, a fractional one
/// one row in micro-units under the class's micros thing; an absent count states no row and is a gap. A gap
/// (`unread`, or an absent count) states ONE LEDGER_UNREAD: LU_TRUNCATED on a cut answer, LU_UNREADABLE
/// otherwise.
fn state_counts(
    out: &mut impl Writer,
    counts: crate::reading::Counts,
    mut unread: bool,
    cut: bool,
) -> Result<(), Fail> {
    for units in counts.into_iter().flatten() {
        let (class, micros) = tail::BILLABLE_CLASSES[units.class as usize];
        let thing = match (units.source, micros) {
            (Source::Reported, _) => class,
            (Source::ReportedMicros, Some(micros)) => micros,
            (Source::ReportedMicros, None) | (Source::Absent, _) => {
                unread = true;
                continue;
            }
        };
        ledger::put(out, thing, units.amount)?;
    }
    if unread {
        let reason = if cut {
            ledger::LU_TRUNCATED
        } else {
            ledger::LU_UNREADABLE
        };
        ledger::put_unread(out, reason)?;
    }
    Ok(())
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
        // A dialect's decision call may also take its spec's form: the JSON request is one part,
        // and is what the rest of this read judges. A form the plane cannot read as the far end
        // would is a body the spec does not admit: 422, before anything is forwarded. Busbar's
        // own classify contract is no dialect's and takes none.
        let has_attachments = if op != ops::OP_CLASSIFY {
            let types = req
                .headers
                .get()
                .iter()
                .filter(|pair| pair.name.get().eq_ignore_ascii_case(FIELD_CONTENT_TYPE))
                .map(|pair| pair.value.get());
            match crate::dialect::read_form(dialect, types, whole) {
                Ok(Some((form, has_attachments))) => {
                    session.form = Some(form);
                    has_attachments
                }
                Ok(None) => false,
                Err(why) => {
                    respond_local(out, dialect, 422, why)?;
                    return Ok(session);
                }
            }
        } else {
            false
        };
        let body = session
            .form
            .as_ref()
            .map_or(whole, |form| form.document(whole));
        // What the route's dialect asks of its request beyond the one read, as its reader
        // states it.
        let rules = crate::dialect::request(dialect);
        let refused = match op {
            ops::OP_CLASSIFY => match classify::Request::parse(body) {
                Ok(request) => {
                    session.classification = Some(request);
                    None
                }
                Err(why) => Some(why),
            },
            _ => rules
                .bound
                .and_then(|limit| decision::bounded(body, limit).err()),
        };
        if let Some(why) = refused {
            respond_local(out, dialect, 400, why)?;
            return Ok(session);
        }
        // The body is read whole once, here: it is valid, what model it names, and where. A dialect
        // that bounds its request judges its document on the same read: sound, then naming a model.
        let facts = crate::dialect::read_facts(dialect, body);
        if rules.bound.is_some() {
            let missing = matches!(facts.model, Ok(None)).then_some(request::MISSING_MODEL);
            if let Some(why) = decision::distinct(facts.model.is_ok(), facts.document)
                .err()
                .or(missing)
            {
                respond_local(out, dialect, 400, why)?;
                return Ok(session);
            }
        }
        let model = match facts.named() {
            Ok(model) => model,
            Err(unrouted) => {
                respond_local(out, dialect, rules.status(&unrouted), unrouted.text())?;
                return Ok(session);
            }
        };
        // The one conversation turn a hook is shown, built before anything is answered: a dialect
        // that bounds its request bounds it too, and refuses a request whose turn outgrows the
        // bound. A form contributes only its request part, so a form with attachments is incomplete.
        let projected = req.flags & plane::RQ_PROJECT != 0;
        if projected {
            let limit = rules.bound.unwrap_or(usize::MAX);
            if let Err(why) = bounded_projection(facts.document, limit, &mut session.encoded) {
                respond_local(out, dialect, 400, why)?;
                return Ok(session);
            }
        }
        out.put_pod(tag::FORWARD, &Forward { flags: 0, _r: 0 })?;
        if let Some(model) = model {
            out.put_fact_text(plane::W_MEMBER, model)?;
        }
        if projected {
            project(out, model, &facts, !has_attachments, &session.encoded)?;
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
        (session.named, session.model_at) = facts
            .model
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
        let Some((dialect, request)) = driven::dialect_of(target.protocol.get())
            .and_then(|d| driven::attempt_request(d).map(|r| (d, r)))
        else {
            return decline(out, FOREIGN_DIALECT);
        };
        // The registry decides whether the caller's request is represented to this member: the
        // classify contract where the member's dialect writes it, any other request where the
        // member's dialect relays or renders it. A pair it refuses is declined before dialling.
        let represented = if s.classification.is_some() {
            crate::dialect::classify_reaches(dialect)
        } else {
            crate::dialect::reaches(s.dialect, dialect)
        };
        if let Err(why) = represented {
            s.candidate_preparation.record_decline(why);
            return decline(out, why);
        }
        s.encoded.clear();
        let upstream = target.member.get();
        let upstream = (!upstream.is_empty()).then_some(upstream);
        // A classification is rendered by the member's dialect writer; any other request, for a
        // member of another dialect, is read into the IR and rendered by that dialect's writer;
        // a member the registry names no writer for is relayed the caller's bytes.
        let translated = match &s.classification {
            Some(request) => Some(crate::dialect::classify_request(
                dialect,
                request,
                upstream,
                &mut s.encoded,
            )),
            None => {
                crate::dialect::write_request(dialect, &s.body, target.member.get(), &mut s.encoded)
            }
        };
        if let Some(Err(why)) = translated {
            s.encoded.clear();
            s.candidate_preparation.record_decline(why);
            return decline(out, why);
        }
        // A new attempt starts a new far-end answer.
        s.far_dialect = dialect;
        s.far_answer = crate::dialect::answer(dialect);
        s.reading = FarEndReading::for_dialect(dialect);
        s.status = None;
        s.classified.clear();
        s.overflow = false;
        s.retry_after.clear();
        s.status_fields = StatusFields::default();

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
        if translated.is_some() {
            out.put(tag::UP_BODY, &s.encoded)?;
        } else if let Some(parts) = request::splice_parts(
            &s.body,
            s.named.as_ref().zip(s.model_at),
            upstream,
            &mut s.encoded,
        ) {
            out.put_parts(tag::UP_BODY, &parts)?;
        } else {
            out.put(tag::UP_BODY, &s.body)?;
        }
        s.candidate_preparation = CandidatePreparation::Prepared;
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
            // Render exhaustion in the caller's dialect. An all-local failure gets its own 400.
            plane::FROM_CORE if flags & plane::P_EXHAUSTED != 0 => {
                if let CandidatePreparation::Declined(why) = s.candidate_preparation {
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
                if let Some(limit) = crate::dialect::request(s.dialect).bound {
                    decision::document(&scratch.out, limit)
                        .map_err(|why| Fail::refused_because(refused::R_INVALID, why))?;
                }
                // Both the upstream writer and response reader use the parsed classification.
                // Validate the replacement before changing the session.
                let classification = s
                    .classification
                    .is_some()
                    .then(|| classify::Request::parse(&scratch.out))
                    .transpose()
                    .map_err(|why| Fail::refused_because(refused::R_INVALID, why))?;
                let model_at = crate::dialect::read_facts(s.dialect, &scratch.out)
                    .model
                    .ok()
                    .flatten()
                    .map(|(_, at)| at);
                let offset = match &mut s.form {
                    Some(form) => {
                        if !form.replace_request(&mut s.body, &scratch.out) {
                            return Err(Fail::refused_because(
                                refused::R_INVALID,
                                crate::dialect::REWRITE_SPLITS,
                            ));
                        }
                        form.request.start
                    }
                    None => {
                        s.body = scratch.out;
                        0
                    }
                };
                // The rewrite keeps the caller's `model` and moves it: its place is read again.
                s.model_at = model_at.map(|at| shifted(at, offset));
                s.classification = classification;
                Ok(())
            }
            Ok(Some(driven::Rewrite::Unchanged)) => Ok(()),
            Ok(None) => Err(Fail::refused_because(
                refused::R_INVALID,
                "the rewrite names no document this plane can apply",
            )),
            Err(driven::NotApplied::Model(other)) => {
                cold::rewrite_names_another_model(h, &other.named);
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

    /// RENDER_REFUSAL: a core decision, its 401 to an unverified caller included (D311), in the
    /// client's dialect, derived from the route's path.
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
        let dialect = driven::dialect_at(req.path.get()).unwrap_or(crate::dialect::UNROUTED);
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
            if s.far_answer.rendered {
                if let Some(retry_after) = head.retry_after {
                    s.retry_after.extend_from_slice(retry_after);
                }
                if s.classification.is_none() {
                    write_status_fields(head.status, bytes, &mut s.status_fields.0)?;
                }
            }
            // A provider non-success ends target selection. Buffered routes still
            // validate or replace that reply before responding to the caller.
            if let Some(class) = failure_class(head.status) {
                let attempt = AttemptRec {
                    verdict: plane::ATT_RELAY,
                    class,
                    retry_after_s: head.retry_after_s,
                };
                out.put_pod_tail(tag::ATTEMPT, &attempt, b"")?;
            }
            if s.classification.is_none() && !s.far_answer.rendered {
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
                // A dialect whose wait is relayed hands it to the caller with its answer.
                if s.far_answer.relays_wait {
                    if let Some(wait) = head.retry_after {
                        out.put_pair(rtag::PAIR, crate::codec::FIELD_RETRY_AFTER, wait)?;
                    }
                }
                write_status_fields(head.status, bytes, out)?;
            }
            return Ok(());
        }
        if flags & plane::P_BODY != 0 {
            Self::far_end_body(s, bytes, out)?;
        }
        let cut = flags & plane::P_ERROR != 0;
        if flags & plane::P_END != 0 || cut {
            self.finish(h, s, cut, out)?;
        }
        Ok(())
    }

    /// Read billable usage and deliver or buffer the body as the response mode requires.
    fn far_end_body(s: &mut Session, bytes: &[u8], out: &mut impl Writer) -> Result<(), Fail> {
        if s.status.is_none_or(|status| (200..300).contains(&status)) {
            s.reading.piece(bytes);
        }
        if s.classification.is_some() || s.far_answer.rendered {
            if !s.overflow {
                let limit = if s.classification.is_some() {
                    classify::MAX_BYTES
                } else {
                    decision::REPLY_LIMIT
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
        Ok(())
    }

    /// The far end's answer is over (or cut): the client's last record and the usage it bills.
    fn finish(&self, h: &Host, s: &mut Session, cut: bool, out: &mut Out<'_>) -> Result<(), Fail> {
        let mut unreadable = None;
        // INTERFACE-MOVE d1: a cut answer states the counts it read whole and the count the cut hid as
        // LEDGER_UNREAD (LU_TRUNCATED), never a silent zero; a cut non-success states none.
        let mut hid = false;
        let counts = if cut {
            unreadable = s
                .reading
                .cut_refused(s.status)
                .map(|pointer| (pointer, true));
            hid = s.reading.cut_hid(s.status);
            s.reading.cut(s.status)
        } else {
            match s.reading.counts(s.status) {
                Ok(counts) => counts,
                Err(UnreadableUsage(pointer)) => {
                    unreadable = Some((pointer, s.reading.refused_count()));
                    s.reading.floored(s.status)
                }
            }
        };
        if !cut {
            if s.classification.is_none() && s.far_answer.rendered {
                self.rendered_reply(s, out)?;
            }
            if let Some(request) = &s.classification {
                s.encoded.clear();
                let normalized = if !s.overflow && s.reading.success(s.status) {
                    crate::dialect::classify_answer(
                        s.far_dialect,
                        request,
                        &s.classified,
                        &mut s.encoded,
                    )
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
        // INTERFACE-MOVE rows 11 and 20: a count the plane could not read is never billed as a floor. Its row
        // is dropped and the answer states LEDGER_UNREAD once; the rows it read stand. A count that is present but
        // refused, or absent where the dialect requires it, is the same gap (`unreadable`).
        state_counts(out, counts, unreadable.is_some() || hid, cut)?;
        if let Some((pointer, refused)) = unreadable {
            self.unreadable_count(h, s, pointer, refused, out)?;
        }
        Ok(())
    }

    /// A present unreadable count: warned once per instance and member, and the audit row that says the
    /// count was refused (never replaced by a floor) or absent (stated LEDGER_UNREAD, never floored).
    fn unreadable_count(
        &self,
        h: &Host,
        s: &Session,
        pointer: &'static str,
        refused: bool,
        out: &mut Out<'_>,
    ) -> Result<(), Fail> {
        let consequence = if s.reading.native() {
            "unknown or inconsistent native token usage remains unknown; no floor is substituted"
        } else if refused {
            "a present unreadable count is refused, never replaced by a floor"
        } else {
            "no count is present: the decision is stated unread, never replaced by a floor"
        };
        let first = self.first_unreadable(s.far_dialect, pointer);
        let at = if first { level::WARN } else { level::DEBUG };
        cold::unreadable_count(h, at, pointer, consequence, refused, out)
    }

    fn rendered_reply(&self, s: &mut Session, out: &mut Out<'_>) -> Result<(), Fail> {
        s.encoded.clear();
        let status = s.status.unwrap_or(502);
        let result = if s.overflow {
            Err("provider decision response exceeds byte limit")
        } else if (200..300).contains(&status) {
            crate::dialect::read_answer(s.far_dialect, &s.body, &s.classified, &mut s.encoded)
        } else {
            // The far end's error is never relayed in its own envelope: the caller reads its
            // route's error document (`error_body`, the one place a caller's error shape is
            // chosen), the far end's status, code and words unchanged.
            far_error(&s.classified).map(|(code, words)| {
                let status = u16::try_from(status).unwrap_or(502);
                crate::dialect::error_body(s.dialect, status, code.as_deref(), &words, &mut |p| {
                    s.encoded.extend_from_slice(p)
                });
            })
        };
        if let Err(why) = result {
            // END belongs to finish, so render just this bounded error body here.
            s.encoded.clear();
            crate::dialect::refusal_body(s.dialect, 502, why, &mut |piece| {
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
            for record in Records::new(s.status_fields.0.as_bytes()) {
                out.put(rtag::PAIR, record?.body)?;
            }
            out.put(tag::BODY, &s.encoded)?;
        }
        Ok(())
    }
}

/// A far end's error: its code, where it states one as a string, and its words.
type FarError<'a> = (Option<Cow<'a, str>>, Cow<'a, str>);

/// A far end's error document, `{"error": {"message": <string>, "code"?: ...}}`: its code where
/// it is a string (Gemini's `safety`; a number or none is no code) and its words, or why the reply
/// is no such document.
fn far_error(reply: &[u8]) -> decision::Result<FarError<'_>> {
    decision::document(reply, decision::REPLY_LIMIT)?;
    let error = decision::member(reply, "error")?;
    if error.first() != Some(&b'{') {
        return Err("invalid provider error envelope");
    }
    let message = decision::member(error, "message")?;
    decision::string(message, false)?;
    let words = doc::text(message).ok_or("invalid provider error envelope")?;
    Ok((doc::member(error, "code").and_then(doc::text), words))
}

/// Relay all delivered challenges on a 401 or method fields on a 405, in provider order.
fn write_status_fields(status: u32, bytes: &[u8], out: &mut impl Writer) -> Result<(), Fail> {
    let field = match status {
        401 => "www-authenticate",
        405 => "allow",
        _ => return Ok(()),
    };
    for record in Records::new(bytes) {
        let record = record?;
        if record.tag == rtag::PAIR {
            let (name, value) = record.pair()?;
            if name.eq_ignore_ascii_case(field) {
                out.put_pair(rtag::PAIR, field, value)?;
            }
        }
    }
    Ok(())
}

/// `at`, a place in a form's request part, as a place in the whole body (`offset`: the part's start).
const fn shifted(at: At, offset: usize) -> At {
    At {
        start: at.start + offset,
        end: at.end + offset,
    }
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

/// ATTEMPT(ATT_DECLINE) alone, with the reason this member cannot serve the request.
fn decline(out: &mut Out<'_>, why: &str) -> Result<(), Fail> {
    let attempt = AttemptRec {
        verdict: plane::ATT_DECLINE,
        class: plane::FC_PROTOCOL,
        retry_after_s: 0,
    };
    out.put_pod_tail(tag::ATTEMPT, &attempt, why.as_bytes())?;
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
fn project(
    out: &mut Out<'_>,
    model: Option<&str>,
    facts: &decision::RequestFacts<'_>,
    text_complete: bool,
    turn: &[u8],
) -> Result<(), Fail> {
    if let Some(model) = model {
        out.put_fact_text(fact::PJ_MEMBER, model)?;
    }
    out.put_fact(fact::PJ_TOTAL_CHARS, facts.chars() as u64)?;
    out.put_fact(fact::PJ_STREAM, 0)?;
    out.put_fact(fact::PJ_TEXT_COMPLETE, u64::from(text_complete))?;
    out.put(rtag::CONVERSATION, turn)?;
    Ok(())
}

/// The one turn of a projected request, in `bytes`: the request document as the caller's text,
/// refused where it would outgrow `limit`.
fn bounded_projection(body: &[u8], limit: usize, bytes: &mut Vec<u8>) -> decision::Result<()> {
    const HEAD: &[u8] = br#"{"messages":[{"role":"user","content":"#;
    const TAIL: &[u8] = b"}]}";
    // Escaping preserves or expands each byte, and `quoted` writes two quotes.
    const OVERHEAD: usize = HEAD.len() + TAIL.len() + 2;
    let Some(minimum) = body.len().checked_add(OVERHEAD).filter(|&len| len <= limit) else {
        bytes.clear();
        return Err(decision::OUTPUT_TOO_LARGE);
    };

    // Leave room for common JSON escapes while respecting the projection limit.
    let target = minimum.saturating_add(5).min(limit);
    bytes.reserve(target.saturating_sub(bytes.len()));
    let mut out = decision::Output::new(bytes, limit);
    out.raw(HEAD);
    out.quoted(|put| put(body));
    out.raw(TAIL);
    out.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// THE PLANE'S LEDGER (SDK rc.2, money out of the plane ABI): the plane declares the things it counts as
    /// generic `D_LEDGER` items, each once and price-required (flags 0): `decision`, `request` and the two
    /// token things, then the micro-unit things a fractional report is stated in (the generic record carries no
    /// scale). It declares ONE `D_LEDGER_SUM`, `tokens` over exactly the two token things, in the old D_UNIT_SUM
    /// body grammar. No retired plane class item (D_USAGE_CLASS 0x0183, D_UNIT_SUM 0x01C8) is described.
    #[test]
    fn the_plane_describes_its_ledger_things_and_the_tokens_sum() {
        use busbar_plugin_abi::host::HostFns;
        use busbar_plugin_abi::plugin::__rt::{host::OutLease, image::Admitted};
        use busbar_plugin_abi::types::Status;

        static HOST: Host = Host::new(
            0,
            HostFns {
                now: None,
                mono: None,
                random: None,
                crypto: None,
                log: None,
                log_level: None,
                grow: None,
                deployment: None,
                service: None,
            },
        );
        let image = Admitted::linked(&crate::PLUGIN).expect("linked plane");
        let mut out = OutLease::new(vec![0; 1 << 16], 1 << 16).expect("answer storage");
        assert_eq!(image.describe(&HOST, &mut out), Status::OK);
        let (things, sums, retired) = out.with_answer(|bytes| {
            let recs: Vec<_> = Records::new(bytes).map(|r| r.expect("framed")).collect();
            let things: Vec<(String, u32)> = recs
                .iter()
                .filter(|r| r.tag == crate::ledger::D_LEDGER)
                .map(|r| {
                    let (thing, flags) = crate::ledger::decl(r.body).expect("a D_LEDGER body");
                    (thing.to_owned(), flags)
                })
                .collect();
            let sums: Vec<Vec<u8>> = recs
                .iter()
                .filter(|r| r.tag == crate::ledger::D_LEDGER_SUM)
                .map(|r| r.body.to_vec())
                .collect();
            let retired = recs
                .iter()
                .filter(|r| r.tag == 0x0183 || r.tag == 0x01C8)
                .count();
            (things, sums, retired)
        });
        let names: Vec<&str> = things.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(
            names,
            [
                "decision",
                "request",
                "input_tokens",
                "output_tokens",
                "decision_micros",
                "input_tokens_micros",
                "output_tokens_micros",
            ]
        );
        assert!(
            things.iter().all(|(_, flags)| *flags == 0),
            "price-required"
        );
        assert_eq!(retired, 0, "no retired plane money item is described");
        assert_eq!(sums.len(), 1, "one sum");
        let declared = |thing: &str| names.contains(&thing);
        let sum = busbar_plugin_abi::unit_sum::read(&sums[0], &declared).expect("a loadable sum");
        assert_eq!(sum.name, "tokens");
        let members = sum
            .classes
            .collect::<Result<Vec<_>, _>>()
            .expect("judged members");
        assert_eq!(members, ["input_tokens", "output_tokens"]);
    }

    /// The answer's ledger: a whole count is one LEDGER row under its class, a fractional one is its micro-units
    /// under the class's micros thing, a zero states no row, and a gap states ONE LEDGER_UNREAD (LU_TRUNCATED on
    /// a cut answer, else LU_UNREADABLE). No retired USAGE or USAGE_UNREAD is stated.
    #[test]
    fn the_counts_are_stated_as_ledger_rows_and_one_unread_mark() {
        use crate::reading::Units;
        let units = |class: u32, source: Source, amount: u64| Units {
            class,
            source,
            amount,
        };
        let stated = |out: &Reply| {
            let recs: Vec<_> = Records::new(out.as_bytes())
                .map(|r| r.expect("framed"))
                .collect();
            assert!(!recs.iter().any(|r| r.tag == 0x0118 || r.tag == 0x0202));
            let rows: Vec<(String, u64)> = recs
                .iter()
                .filter(|r| r.tag == ledger::LEDGER)
                .map(|r| {
                    let (thing, count) = ledger::row(r.body).expect("a LEDGER row");
                    (thing.to_owned(), count)
                })
                .collect();
            let marks: Vec<u8> = recs
                .iter()
                .filter(|r| r.tag == ledger::LEDGER_UNREAD)
                .map(|r| r.body[0])
                .collect();
            (rows, marks)
        };
        let counts = [
            Some(units(
                tail::CLASS_DECISION_INDEX,
                Source::ReportedMicros,
                2_500_000,
            )),
            Some(units(tail::CLASS_FEE_INDEX, Source::Reported, 1)),
            Some(units(tail::CLASS_INPUT_TOKENS_INDEX, Source::Reported, 31)),
            Some(units(tail::CLASS_OUTPUT_TOKENS_INDEX, Source::Reported, 0)),
        ];
        let mut out = Reply::new();
        state_counts(&mut out, counts, false, false).expect("room");
        assert_eq!(
            stated(&out),
            (
                vec![
                    ("decision_micros".to_owned(), 2_500_000),
                    ("request".to_owned(), 1),
                    ("input_tokens".to_owned(), 31),
                ],
                vec![]
            )
        );

        let absent = [
            Some(units(tail::CLASS_DECISION_INDEX, Source::Absent, 0)),
            Some(units(tail::CLASS_FEE_INDEX, Source::Reported, 1)),
            None,
            None,
        ];
        let mut out = Reply::new();
        state_counts(&mut out, absent, false, false).expect("room");
        assert_eq!(
            stated(&out),
            (vec![("request".to_owned(), 1)], vec![ledger::LU_UNREADABLE])
        );
        let mut out = Reply::new();
        state_counts(&mut out, absent, true, true).expect("room");
        assert_eq!(
            stated(&out),
            (vec![("request".to_owned(), 1)], vec![ledger::LU_TRUNCATED]),
            "one mark per answer, never two"
        );
    }

    #[test]
    fn every_route_names_a_dialect_and_an_op_class_it_serves() {
        for (id, path, dialect, op) in crate::dialect::ROUTES {
            assert_eq!(driven::route_of(*id), Some((*dialect, *op)));
            assert!(path.starts_with('/'));
            assert!((*dialect as usize) < crate::dialect::DIALECTS.len());
        }
        assert_eq!(driven::route_of(0), None);
    }

    #[test]
    fn a_projection_whose_minimum_size_exceeds_the_limit_does_not_reserve() {
        let body = b"{}";
        let expected = br#"{"messages":[{"role":"user","content":"{}"}]}"#;
        let mut bytes = Vec::new();
        let too_small = expected.len() - 1;
        let too_large = Err("decision document exceeds byte limit");

        assert_eq!(bounded_projection(body, too_small, &mut bytes), too_large);
        assert!(bytes.is_empty());
        assert_eq!(bytes.capacity(), 0);

        bounded_projection(body, expected.len(), &mut bytes).unwrap();
        assert_eq!(bytes.as_slice(), expected);

        let capacity = bytes.capacity();
        assert_eq!(bounded_projection(body, too_small, &mut bytes), too_large);
        assert!(bytes.is_empty());
        assert_eq!(bytes.capacity(), capacity);
    }

    #[test]
    fn the_projection_is_bounded_after_json_escaping() {
        let mut bytes = Vec::new();
        bounded_projection(br#"{"input":"a\"b"}"#, decision::REQUEST_LIMIT, &mut bytes).unwrap();
        assert_eq!(
            bytes,
            br#"{"messages":[{"role":"user","content":"{\"input\":\"a\\\"b\"}"}]}"#
        );
        let body = format!(r#"{{"input":"{}"}}"#, "\\\\".repeat(8 * 1024 * 1024));
        assert!(body.len() < decision::REQUEST_LIMIT);
        assert!(bounded_projection(body.as_bytes(), decision::REQUEST_LIMIT, &mut bytes).is_err());
        assert!(bytes.is_empty());
        // The legacy ingress states no bound: the same turn, whatever its size.
        assert!(bounded_projection(body.as_bytes(), usize::MAX, &mut bytes).is_ok());
        assert!(bytes.len() > decision::REQUEST_LIMIT);
    }

    #[test]
    fn route_ids_are_unique_and_nonzero() {
        let mut ids: Vec<u32> = crate::dialect::ROUTES.iter().map(|r| r.0).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), crate::dialect::ROUTES.len());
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
    fn a_body_with_a_known_non_success_status_skips_only_the_usage_scan() {
        let body = br#"{"usage":{"units":2}}"#;
        for (status, scan) in [
            (None, true),
            (Some(199), false),
            (Some(200), true),
            (Some(299), true),
            (Some(300), false),
            (Some(429), false),
        ] {
            for rendered in [false, true] {
                let mut session = Session {
                    status,
                    far_answer: Answer {
                        rendered,
                        ..Answer::RELAYED
                    },
                    ..Session::default()
                };
                let mut out = Reply::new();
                Decisions::far_end_body(&mut session, body, &mut out).unwrap();

                if scan {
                    let counts = session.reading.counts(Some(200)).unwrap();
                    assert_eq!(counts[0].map(|units| units.amount), Some(2));
                } else {
                    assert_eq!(session.reading, FarEndReading::default());
                }
                if rendered {
                    assert_eq!(session.classified.as_slice(), body);
                    assert!(out.is_empty());
                } else {
                    let mut records = Records::new(out.as_bytes());
                    let record = records.next().unwrap().unwrap();
                    assert_eq!(record.tag, tag::BODY);
                    assert_eq!(record.body, body);
                    assert!(records.next().is_none());
                }
            }
        }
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
