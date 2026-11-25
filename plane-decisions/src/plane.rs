// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The decisions plane's `Open` and `Plane` impls (IF §8.6): routes, dialects and classes in `describe`,
//! the request read for its model, the one upstream decision call, the far end's answer relayed and its
//! usage stated, a hook's rewrite and the sessionless refusal.

use std::collections::BTreeSet;
use std::sync::Mutex;

use busbar_plugin_sdk::host::level;
use busbar_plugin_sdk::plane;
use busbar_plugin_sdk::typed::plane::{
    Answer as Rec, Answers, Body, Held, Items, Out, Piece, Plane, Req, Res, Sink, Staged, Target,
    LU_TRUNCATED, LU_UNREADABLE, MICROS,
};
use busbar_plugin_sdk::typed::{fact, failed, refused, Ctx, Describe, Endpoints, Fail, Plugin};

use crate::codec::{CONTENT_TYPE_JSON, FIELD_CONTENT_TYPE};
use crate::cold::{self, respond_local};
use crate::dialect::HEAD_READ;
use crate::doc;
use crate::driven::{self, tail, FarEndReading, RelayedFields, Source, UnreadableUsage};
use crate::ir::answer::Answer;
use crate::ir::request::{self, At, ModelRead};
use crate::ir::{classify, decision};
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
    /// The `catalog` of the `decisions:` block this instance was opened with, indexed once by
    /// member: the model listing reads each member's entry from it.
    catalog: listing::Catalog,
    /// Each `(dialect, member)` whose unreadable count this instance has warned of: unreadable usage is
    /// benign-recurring, warned once per instance and member, and logged at debug after that.
    unreadable: Mutex<BTreeSet<(u32, &'static str)>>,
    /// The model listing's body, reused by every render and cleared per use.
    listing: Mutex<Vec<u8>>,
}

impl Decisions {
    /// RENDER_CATALOG: the members core lists (`arg`: one CAT_MEMBER each), as the jev dialect's
    /// `{"models":[...]}`, one answer: RESPOND, the document type, one BODY, END.
    fn render_listing(&self, arg: &[u8], out: &mut Out) -> Res {
        for record in Answers::new(arg) {
            record?;
        }
        let names = Answers::new(arg).filter_map(|record| match record {
            Ok(Rec::CatMember(name)) => Some(name),
            _ => None,
        });
        out.respond(200, 0)?;
        out.pair(FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)?;
        // The reused buffer is held only to take it and give it back: listings render in parallel.
        let mut body = std::mem::take(
            &mut *self
                .listing
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let written = listing::write_body(out, &self.catalog, names, &mut body);
        *self
            .listing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = body;
        if written.is_err() {
            return Err(Fail::failed(failed::F_LIMIT));
        }
        out.end()?;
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
    /// Zero-copy held request body when core offered `RQ_BODY_HELD`.
    held_body: Option<Held>,
    /// The request body when not held zero-copy or after a hook's rewrite replaces it.
    body: Vec<u8>,
    /// Multipart form state: the caller's document type and where the JSON request
    /// part sits in `body`. `None`: `body` is the JSON request itself.
    form: Option<crate::dialect::Form>,
    /// Whether `form` carried attachment parts beyond the JSON request part.
    has_attachments: bool,
    /// Whether the current request document already passed bounded unique-key validation.
    document_validated: bool,
    /// Whether a hook rewrite replaced the client request body (forbids `UP_BODY_UNCHANGED`).
    rewrote: bool,
    /// The current attempt's model name, kept only where its answer is rendered.
    far_model: Vec<u8>,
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
    /// Whether this attempt's usage was stated: with its answer's last piece, or when the caller left.
    usage_stated: bool,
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
struct StatusFields(Staged);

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
    /// Speculatively prepared inline during `request`; reset if core calls `upstream` on attempt 1.
    InlinePrepared,
    Prepared,
}

impl CandidatePreparation {
    fn record_decline(&mut self, why: &'static str) {
        if !matches!(self, Self::Prepared | Self::InlinePrepared) {
            *self = Self::Declined(why);
        }
    }
}

/// Target identity shared between `Plane::request` inline candidates and `Plane::upstream`.
#[derive(Clone, Copy)]
struct UpstreamTarget<'a> {
    protocol: &'a str,
    member: &'a str,
    base_path: &'a str,
}

impl Plugin for Decisions {
    const SCHEMA: &'static str = settings::SCHEMA;

    fn open(_cx: Ctx<'static>, settings: &[u8]) -> Result<Self, Fail> {
        settings::judge(settings)?;
        Ok(Self {
            catalog: cold::catalog(settings),
            ..Self::default()
        })
    }

    /// DRY_RUN: the bag is one JSON object. No endpoint: the dial is core's.
    fn check(_cx: Ctx<'static>, settings: &[u8], _ends: &mut Endpoints<'_>) -> Result<(), Fail> {
        settings::judge(settings)
    }

    fn describe(d: &mut Describe<'_>) {
        d.root_term(ROOT_TERM);
        for (id, path, ..) in crate::dialect::ROUTES {
            d.route(*id, METHOD_POST, 0, path, CALLER_HOLDER);
            // The route's record: every route states it, so none can be mounted unadmitted.
            DECISION.state(d, *id);
            // Every refusal on the route is rendered in its dialect's error envelope, core's 401 to
            // an unverified caller included (D311; TypeSafe OpenAPI 0.2.0: `authentication_error`).
            // Core keeps the status, the challenge and the words, so every unverified caller of the
            // route still receives one identical answer.
            d.refusal_envelope(*id);
        }
        // The model listing, at TypeSafe's `GET /v1/models` and at this plane's own prefix, answered by
        // `render` over the members the caller's grant reaches (a listing opens no unit and moves no
        // money). `/v1/models` is also the LLM plane's listing: core arbitrates a path more than one
        // plane lists on by what the caller may see.
        for (id, path) in listing::ROUTES {
            d.route(id, METHOD_GET, plane::ROUTE_CATALOG, path, CALLER_HOLDER);
            LISTING.state(d, id);
            d.refusal_envelope(id);
        }
        for word in crate::dialect::DIALECTS {
            d.provider_protocol(word);
        }
        // The default outbound binding of a keyed member per protocol word: core binds the style and
        // settings opaquely when a provider entry states a key and no `auth:` (the plane never sees the key).
        for (index, word) in (0u32..).zip(crate::dialect::DIALECTS) {
            let (style, settings) = cold::protocol_auth(index, word);
            d.protocol_auth(word, style, &settings);
        }
        d.provider_schema(PROVIDER_SCHEMA);
        // Where this plane's members sit in its block: every `models` entry is one member, read by
        // core with its member grammar and served on this plane alone (ROOT-TERM-CUT G4).
        d.upstream_path(MEMBER_PATH);
        // The words core publishes its series under and names its members by. No member-set path: no member
        // set sits in the `decisions:` block.
        for &(slot, word) in METRIC_WORDS {
            d.metric_label(slot, word);
        }
        // The generic ledger: every billable class is a thing, and the token classes sum to `tokens`.
        for class in tail::BILLABLE_CLASSES {
            d.ledger(class);
        }
        d.ledger_sum(tail::TOKENS_SUM, &tail::TOKEN_CLASSES);
        // D_REWRITE_KEY (SECURITY, PT2b F13G): a hook's REWRITE is read for its `messages` alone
        // (`driven::rewrite_document`); core hands this plane no REWRITE carrying any other key.
        plane::rewrite_key(d, "messages");
        for name in HEAD_READ {
            plane::head_read(d, name);
        }
        d.single_ask();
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

/// The answer's ledger (SDK rc.2): each count is one LEDGER row, its total in millionths under its class (a
/// whole count scaled, a fractional one as read). A zero count and an absent one state no row; an absent count
/// is a gap. A gap (`unread`, or an absent count) states ONE LEDGER_UNREAD: LU_TRUNCATED on a cut answer,
/// LU_UNREADABLE otherwise.
fn state_counts(
    out: &mut impl Sink,
    counts: crate::reading::Counts,
    mut unread: bool,
    cut: bool,
) -> Result<(), Fail> {
    for units in counts.into_iter().flatten() {
        let total_micros = match units.source {
            Source::Reported => units.amount.checked_mul(MICROS),
            Source::ReportedMicros => Some(units.amount),
            Source::Absent => None,
        }
        // A total past the signed 64-bit store column a count is kept in is no total the ledger
        // can hold: unread, as a legacy count past it is (`reading::COUNT_MAX_MICROS`).
        .filter(|total| i64::try_from(*total).is_ok());
        match total_micros {
            Some(0) => {}
            Some(total_micros) => {
                out.ledger(tail::BILLABLE_CLASSES[units.class as usize], total_micros)?;
            }
            None => unread = true,
        }
    }
    if unread {
        let reason = if cut { LU_TRUNCATED } else { LU_UNREADABLE };
        out.ledger_unread(reason)?;
    }
    Ok(())
}

impl Plane for Decisions {
    type Session = Session;
    const METHODS: u64 = METHODS;

    fn request(&self, _cx: Ctx, req: &Req, lent: Body, out: &mut Out) -> Res<Session> {
        let Some((dialect, op)) = driven::route_of(req.route()) else {
            return Err(Fail::refused_because(
                refused::R_NOT_FOUND,
                "the request names no route this plane declares",
            ));
        };
        let whole = lent.get();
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
                .headers()
                .filter(|(name, _)| name.eq_ignore_ascii_case(FIELD_CONTENT_TYPE))
                .map(|(_, value)| value);
            match crate::dialect::read_form(dialect, types, whole) {
                Ok(Some((form, has_attachments))) => {
                    session.form = Some(form);
                    session.has_attachments = has_attachments;
                    has_attachments
                }
                Ok(None) => false,
                Err(why) => {
                    respond_local(out, dialect, 422, why)?;
                    out.finish_closed()?;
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
        if op == ops::OP_CLASSIFY {
            match classify::Request::parse(body) {
                Ok(request) => session.classification = Some(request),
                Err(why) => {
                    respond_local(out, dialect, 400, why)?;
                    out.finish_closed()?;
                    return Ok(session);
                }
            }
        }
        // The body is read whole once, here: it is valid, what model it names, and where. A dialect
        // that bounds its request judges its document on the same read: sound, then naming a model.
        let facts = crate::dialect::read_facts(dialect, body);
        if rules.bound.is_some() {
            let missing = matches!(facts.model, Ok(None)).then_some(request::MISSING_MODEL);
            if let Some(why) = facts.document_error.or(missing) {
                respond_local(out, dialect, 400, why)?;
                out.finish_closed()?;
                return Ok(session);
            }
            session.document_validated = rules.bound == Some(decision::REQUEST_LIMIT);
        }
        let model = match facts.named() {
            Ok(model) => model,
            Err(unrouted) => {
                respond_local(out, dialect, rules.status(&unrouted), unrouted.text())?;
                out.finish_closed()?;
                return Ok(session);
            }
        };
        // The one conversation turn a hook is shown, built before anything is answered: a dialect
        // that bounds its request bounds it too, and refuses a request whose turn outgrows the
        // bound. A form contributes only its request part, so a form with attachments is incomplete.
        let projected = req.flags() & plane::RQ_PROJECT != 0;
        if projected {
            let limit = rules.bound.unwrap_or(usize::MAX);
            if let Err(why) = bounded_projection(facts.document, limit, &mut session.encoded) {
                respond_local(out, dialect, 400, why)?;
                out.finish_closed()?;
                return Ok(session);
            }
        }
        out.forward(0)?;
        if let Some(model) = model {
            out.fact_text(plane::W_MEMBER, model)?;
        }
        if projected {
            project(out, model, &facts, !has_attachments, &session.encoded)?;
            session.encoded.clear();
        }
        session.caller =
            driven::relayed_fields(req.headers().map(|(name, value)| (name.as_bytes(), value)));
        // The model's place is kept in the whole body: in a form, past the request part's start.
        let offset = session.form.as_ref().map_or(0, |form| form.request.start);
        (session.named, session.model_at) = facts
            .model
            .ok()
            .flatten()
            .map(|(model, at)| (model, shifted(at, offset)))
            .unzip();
        if let Some(held) = lent.hold() {
            session.held_body = Some(held);
        } else {
            session.body.extend_from_slice(whole);
        }
        if !projected {
            if let Some(cand) = req.candidate_target() {
                let target = UpstreamTarget {
                    protocol: cand.protocol,
                    member: cand.member,
                    base_path: cand.base_path,
                };
                Self::prepare_upstream(&mut session, target, true, out)?;
            }
        }
        Ok(session)
    }

    fn upstream(&self, _cx: Ctx, s: &mut Session, target: &Target, out: &mut Out) -> Res {
        if matches!(
            s.candidate_preparation,
            CandidatePreparation::InlinePrepared
        ) {
            // Attempt <= 1 means core discarded the speculative inline plan without dialing it.
            s.candidate_preparation = if target.attempt() <= 1 {
                CandidatePreparation::Pending
            } else {
                CandidatePreparation::Prepared
            };
        }
        Self::prepare_upstream(
            s,
            UpstreamTarget {
                protocol: target.protocol(),
                member: target.member(),
                base_path: target.base_path(),
            },
            false,
            out,
        )
    }

    fn piece(&self, cx: Ctx, s: &mut Session, piece: Piece, out: &mut Out) -> Res {
        let Piece {
            from,
            exchange,
            flags,
            bytes,
        } = piece;
        match from {
            plane::FROM_UPSTREAM if exchange == 0 => self.far_end(cx, s, piece, out),
            // Render exhaustion in the caller's dialect. An all-local failure gets its own 400.
            plane::FROM_CORE if flags & plane::P_EXHAUSTED != 0 => {
                if let CandidatePreparation::Declined(why) = s.candidate_preparation {
                    return respond_local(out, s.dialect, 400, why);
                }
                let (status, text) = refusal_of(bytes)?;
                respond_local(out, s.dialect, status, text)
            }
            // The caller left mid-answer and core abandons the exchange. The far end did the work, so
            // what it reported is stated as a cut answer's; nobody is left to answer.
            plane::FROM_CORE if flags & plane::P_CLIENT_GONE != 0 && s.status.is_some() => {
                self.state_usage(cx, s, true, out)
            }
            _ => Ok(()),
        }
    }

    /// The request is over. Usage was stated with the answer's last piece, or when the caller left;
    /// nothing is owed.
    fn end(&self, _cx: Ctx, _s: Session, _out: &mut Out) -> Res {
        Ok(())
    }

    /// A hook's REWRITE: the request-stage hook's document replaces the request wholesale
    /// ([`driven::rewritten_read`]). A rewrite naming another model is never a switch of provider.
    fn rewrite(&self, cx: Ctx, s: &mut Session, conversation: &[u8], _out: &mut Out) -> Res {
        let routed = match &s.named {
            Some(ModelRead::Text(name)) => name.as_str(),
            _ => "",
        };
        let mut scratch = doc::Scratch::default();
        // In a form, the hook's document is the request part's: the image parts stay as sent.
        let body = body_slice(s.held_body.as_ref(), &s.body);
        let document = s.form.as_ref().map_or(body, |form| form.document(body));
        match driven::rewritten_read(
            document,
            s.named.as_ref(),
            conversation,
            routed,
            &mut scratch,
        ) {
            Ok(Some(driven::Rewrite::Replaced)) => {
                let facts = crate::dialect::read_facts(s.dialect, &scratch.out);
                let (model_at, document_error) = (
                    facts.model.ok().flatten().map(|(_, at)| at),
                    facts.document_error,
                );
                if crate::dialect::request(s.dialect).bound.is_some() {
                    if let Some(why) = document_error {
                        return Err(Fail::refused_because(refused::R_INVALID, why));
                    }
                }
                // Both the upstream writer and response reader use the parsed classification.
                // Validate the replacement before changing the session.
                let classification = s
                    .classification
                    .is_some()
                    .then(|| classify::Request::parse(&scratch.out))
                    .transpose()
                    .map_err(|why| Fail::refused_because(refused::R_INVALID, why))?;
                let offset = match &mut s.form {
                    Some(form) => {
                        if let Some(held) = s.held_body.as_ref() {
                            if !form.accepts_request(held.get(), &scratch.out) {
                                return Err(Fail::refused_because(
                                    refused::R_INVALID,
                                    crate::dialect::REWRITE_SPLITS,
                                ));
                            }
                            s.body.clear();
                            s.body.extend_from_slice(held.get());
                            s.held_body = None;
                        }
                        if !form.replace_request(&mut s.body, &scratch.out) {
                            return Err(Fail::refused_because(
                                refused::R_INVALID,
                                crate::dialect::REWRITE_SPLITS,
                            ));
                        }
                        form.request.start
                    }
                    None => {
                        s.held_body = None;
                        s.body = scratch.out;
                        0
                    }
                };
                // The rewrite keeps the caller's `model` and moves it: its place is read again.
                s.model_at = model_at.map(|at| shifted(at, offset));
                s.classification = classification;
                s.rewrote = true;
                s.document_validated =
                    crate::dialect::request(s.dialect).bound == Some(decision::REQUEST_LIMIT);
                Ok(())
            }
            Ok(Some(driven::Rewrite::Unchanged)) => Ok(()),
            Ok(None) => Err(Fail::refused_because(
                refused::R_INVALID,
                "the rewrite names no document this plane can apply",
            )),
            Err(driven::NotApplied::Model(other)) => {
                cold::rewrite_names_another_model(cx, &other.named);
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
    fn render(&self, _cx: Ctx, req: &Req, what: u32, arg: &[u8], out: &mut Out) -> Res {
        if what == plane::RENDER_CATALOG {
            return self.render_listing(arg, out);
        }
        if what != plane::RENDER_REFUSAL {
            return Err(Fail::unsupported());
        }
        let (status, text) = refusal_of(arg)?;
        let dialect = driven::dialect_at(req.path()).unwrap_or(crate::dialect::UNROUTED);
        respond_local(out, dialect, status, text)
    }
}

impl Decisions {
    /// Prepare exchange 0 upstream records for `target`. When `inline` is true (called from
    /// `Plane::request`), any mismatch or inability to format returns `Ok(())` without writing
    /// upstream records or recording a decline so core falls back to `Plane::upstream`.
    fn prepare_upstream(
        s: &mut Session,
        target: UpstreamTarget<'_>,
        inline: bool,
        out: &mut impl Sink,
    ) -> Res {
        // A dialect no claim of this plane names is declined, never dialled at another dialect's path.
        let Some((dialect, request)) = driven::dialect_of(target.protocol)
            .and_then(|d| driven::attempt_request(d).map(|r| (d, r)))
        else {
            return if inline {
                Ok(())
            } else {
                decline(out, FOREIGN_DIALECT)
            };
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
            if inline {
                return Ok(());
            }
            s.candidate_preparation.record_decline(why);
            return decline(out, why);
        }
        s.encoded.clear();
        let upstream = (!target.member.is_empty()).then_some(target.member);
        let effective_model = upstream.unwrap_or(match &s.named {
            Some(ModelRead::Text(name)) => name.as_str(),
            _ => "",
        });
        let body = body_slice(s.held_body.as_ref(), &s.body);
        let doc_body = s.form.as_ref().map_or(body, |form| form.document(body));
        // A classification is rendered by the member's dialect writer; any other request, for a
        // member of another dialect, is read into the canonical IR and rendered by that dialect's
        // writer; a same-dialect pair takes the zero-overhead native relay fast path.
        let translated = match &s.classification {
            Some(request) => Some(crate::dialect::classify_request(
                dialect,
                request,
                upstream,
                &mut s.encoded,
            )),
            None => crate::dialect::write_request_with(
                (s.dialect, dialect),
                doc_body,
                s.has_attachments,
                &mut s.document_validated,
                effective_model,
                &mut s.encoded,
            ),
        };
        if let Some(Err(why)) = translated {
            s.encoded.clear();
            if inline {
                return Ok(());
            }
            s.candidate_preparation.record_decline(why);
            return decline(out, why);
        }
        let routed = if translated.is_none() && s.model_at.is_some() {
            match crate::dialect::routed_parts(dialect, body_slice(s.held_body.as_ref(), &s.body)) {
                Ok(parts) => parts,
                Err(why) => {
                    if inline {
                        return Ok(());
                    }
                    s.candidate_preparation.record_decline(why);
                    return decline(out, why);
                }
            }
        } else {
            None
        };
        // A new attempt starts a new far-end answer.
        s.far_dialect = dialect;
        s.far_answer = if s.classification.is_some() {
            Answer::RELAYED
        } else {
            crate::dialect::answer(s.dialect, dialect)
        };
        s.far_model.clear();
        // Only a rendered answer reads it back; a relay keeps no copy.
        if s.far_answer.rendered {
            s.far_model.extend_from_slice(effective_model.as_bytes());
        }
        s.reading = FarEndReading::for_dialect(dialect);
        s.usage_stated = false;
        s.status = None;
        s.classified.clear();
        s.overflow = false;
        s.retry_after.clear();
        s.status_fields = StatusFields::default();

        // The path is the member's base and the claim's target, written as the one record's two parts.
        let base = target.base_path.trim_end_matches('/');
        out.method(request.verb)?;
        out.path_parts(&[base.as_bytes(), request.target.as_bytes()])?;
        for (name, value) in request.fields {
            // A native form relay keeps the caller's own document type (its boundary); a
            // cross-translated request is always encoded as JSON.
            let value = match &s.form {
                Some(form) if translated.is_none() && name == FIELD_CONTENT_TYPE => {
                    form.content_type.as_slice()
                }
                _ => value,
            };
            out.pair(name, value)?;
        }
        // Only a relay of the caller's own protocol hands the far end the caller's head ([`HEAD_READ`]):
        // a request this plane renders for another dialect, or a classification, carries none of it.
        if translated.is_none() {
            for (name, value) in s.caller.iter() {
                if let Ok(name) = core::str::from_utf8(name) {
                    out.pair(name, value)?;
                }
            }
        }
        let body = body_slice(s.held_body.as_ref(), &s.body);
        if translated.is_some() {
            out.up_body(&s.encoded)?;
        } else if let Some(parts) = routed {
            out.up_body_parts(&parts)?;
        } else if let Some(parts) = request::splice_parts(
            body,
            s.named.as_ref().zip(s.model_at),
            upstream,
            &mut s.encoded,
        ) {
            out.up_body_parts(&parts)?;
        } else if !s.rewrote {
            out.up_body_unchanged()?;
        } else {
            out.up_body(body)?;
        }
        s.candidate_preparation = if inline {
            CandidatePreparation::InlinePrepared
        } else {
            CandidatePreparation::Prepared
        };
        Ok(())
    }

    /// One FROM_UPSTREAM piece of exchange 0: its head, a body piece, its end or its failure.
    /// Handles both split framing and coalesced single-ask (`P_HEAD | P_BODY | P_END`) framing.
    fn far_end(&self, cx: Ctx, s: &mut Session, piece: Piece, out: &mut Out) -> Res {
        let flags = piece.flags;
        let body_bytes = if flags & plane::P_HEAD != 0 {
            let Some((head_bytes, body_bytes)) = piece.head_and_body() else {
                return Err(Fail::failed_because(
                    failed::F_PROTOCOL,
                    "the far end's coalesced piece has a malformed head",
                ));
            };
            Self::far_end_head(s, head_bytes, out)?;
            body_bytes
        } else {
            piece.bytes
        };
        if flags & plane::P_BODY != 0 {
            Self::far_end_body(s, body_bytes, out)?;
        }
        let cut = flags & plane::P_ERROR != 0;
        if flags & plane::P_END != 0 || cut {
            self.finish(cx, s, cut, out)?;
            if !cut && s.status.is_some_and(|status| (200..300).contains(&status)) {
                out.finish_closed()?;
            }
        }
        Ok(())
    }

    /// Parse and relay (or retain for buffered rendering) the upstream response head records.
    fn far_end_head(s: &mut Session, head_bytes: &[u8], out: &mut impl Sink) -> Res {
        let head = Head::of(head_bytes)?;
        s.status = Some(head.status);
        if s.far_answer.rendered {
            if let Some(retry_after) = head.retry_after {
                s.retry_after.extend_from_slice(retry_after);
            }
            if s.classification.is_none() {
                write_status_fields(head.status, head_bytes, &mut s.status_fields.0)?;
            }
        }
        // A provider non-success ends target selection. Buffered routes still
        // validate or replace that reply before responding to the caller.
        if let Some(class) = failure_class(head.status) {
            out.attempt(plane::ATT_RELAY, class, head.retry_after_s, "")?;
        }
        if s.classification.is_none() && !s.far_answer.rendered {
            out.respond(head.status, 0)?;
            if let Some(content_type) = head.content_type {
                out.pair(FIELD_CONTENT_TYPE, content_type)?;
            }
            // A dialect whose wait is relayed hands it to the caller with its answer.
            if s.far_answer.relays_wait {
                if let Some(wait) = head.retry_after {
                    out.pair(crate::codec::FIELD_RETRY_AFTER, wait)?;
                }
            }
            write_status_fields(head.status, head_bytes, out)?;
        }
        Ok(())
    }

    /// Read billable usage and deliver or buffer the body as the response mode requires.
    fn far_end_body(s: &mut Session, bytes: &[u8], out: &mut impl Sink) -> Res {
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
            out.body_unchanged()?;
        }
        Ok(())
    }

    /// The far end's answer is over (or cut): the client's last record, then the usage it bills.
    fn finish(&self, cx: Ctx, s: &mut Session, cut: bool, out: &mut Out) -> Res {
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
                out.respond(status, 0)?;
                out.pair(FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)?;
                out.body(&s.encoded)?;
            }
            out.end()?;
        } else if s.classification.is_some() {
            out.respond(502, 0)?;
            out.pair(FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)?;
            out.body(crate::codec::CLASSIFICATION_UNAVAILABLE)?;
            out.end()?;
        } else if s.far_answer.rendered {
            respond_local(
                out,
                s.dialect,
                502,
                "upstream decision response was truncated",
            )?;
        }
        self.state_usage(cx, s, cut, out)
    }

    /// The usage of this attempt's answer, stated once: its ledger rows, the one unread mark and an
    /// audit row per refused count. `cut` reads the answer as far as it came.
    fn state_usage(&self, cx: Ctx, s: &mut Session, cut: bool, out: &mut Out) -> Res {
        if s.usage_stated {
            return Ok(());
        }
        s.usage_stated = true;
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
        // INTERFACE-MOVE rows 11 and 20: a count the plane could not read is never billed as a floor. Its row
        // is dropped and the answer states LEDGER_UNREAD once; the rows it read stand. A count that is present but
        // refused, or absent where the dialect requires it, is the same gap (`unreadable`).
        state_counts(out, counts, unreadable.is_some() || hid, cut)?;
        if let Some((pointer, refused)) = unreadable {
            self.unreadable_count(cx, s, pointer, refused, out)?;
            // Every other refused measurement keeps its own audit row; LEDGER_UNREAD stays one.
            if refused {
                for other in s.reading.refused_pointers(cut).into_iter().flatten() {
                    if other != pointer {
                        self.unreadable_count(cx, s, other, true, out)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// A present unreadable count: warned once per instance and member, and the audit row that says the
    /// count was refused (never replaced by a floor) or absent (stated LEDGER_UNREAD, never floored).
    fn unreadable_count(
        &self,
        cx: Ctx,
        s: &Session,
        pointer: &'static str,
        refused: bool,
        out: &mut Out,
    ) -> Res {
        let consequence = if s.reading.native() {
            "unknown or inconsistent native token usage remains unknown; no floor is substituted"
        } else if refused {
            "a present unreadable count is refused, never replaced by a floor"
        } else {
            "no count is present: the decision is stated unread, never replaced by a floor"
        };
        let first = self.first_unreadable(s.far_dialect, pointer);
        let at = if first { level::WARN } else { level::DEBUG };
        cold::unreadable_count(cx, at, pointer, consequence, refused, out)
    }

    fn rendered_reply(&self, s: &mut Session, out: &mut Out) -> Res {
        s.encoded.clear();
        let status = s.status.unwrap_or(502);
        let body = body_slice(s.held_body.as_ref(), &s.body);
        let doc_body = s.form.as_ref().map_or(body, |form| form.document(body));
        let fallback_model = core::str::from_utf8(&s.far_model).unwrap_or("");
        let result = if s.overflow {
            Err("provider decision response exceeds byte limit")
        } else if (200..300).contains(&status) {
            crate::dialect::read_answer(
                s.dialect,
                s.far_dialect,
                doc_body,
                &s.classified,
                fallback_model,
                &mut s.encoded,
            )
        } else {
            // The far end's error is never relayed in its own envelope: the caller reads its
            // route's error document (`error_body`, the one place a caller's error shape is
            // chosen), the far end's status, code and words unchanged.
            translated_far_error(
                s.dialect,
                s.far_dialect,
                status,
                &s.classified,
                &mut s.encoded,
            )
        };
        if let Err(why) = result {
            // END belongs to finish, so render just this bounded error body here.
            s.encoded.clear();
            crate::dialect::refusal_body(s.dialect, 502, why, &mut |piece| {
                s.encoded.extend_from_slice(piece)
            });
            out.respond(502, 0)?;
            out.pair(FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)?;
            out.body(&s.encoded)?;
        } else {
            out.respond(status, 0)?;
            out.pair(FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)?;
            // The far end's wait is kept only on a preserved non-success; a translated success has none.
            if !(200..300).contains(&status) && !s.retry_after.is_empty() {
                out.pair(crate::codec::FIELD_RETRY_AFTER, &s.retry_after)?;
            }
            out.staged(&s.status_fields.0)?;
            out.body(&s.encoded)?;
        }
        Ok(())
    }
}

/// The far end's error `reply` in the route `dialect`'s error document, written to `encoded` and
/// bounded like a translated success: an over-limit rendering is an error, never sent.
fn translated_far_error(
    dialect: u32,
    far_dialect: u32,
    status: u32,
    reply: &[u8],
    encoded: &mut Vec<u8>,
) -> decision::Result<()> {
    let (code, words) = crate::dialect::read_error(far_dialect, reply)?;
    let status = u16::try_from(status).unwrap_or(502);
    let mut put = decision::Output::new(encoded, decision::REPLY_LIMIT);
    crate::dialect::error_body(dialect, status, code.as_deref(), &words, &mut |p| {
        put.raw(p)
    });
    put.finish()
}

#[cfg(test)]
fn translated_error(
    dialect: u32,
    status: u32,
    reply: &[u8],
    encoded: &mut Vec<u8>,
) -> decision::Result<()> {
    translated_far_error(dialect, dialect, status, reply, encoded)
}

/// Relay all delivered challenges on a 401 or method fields on a 405, in provider order.
fn write_status_fields(status: u32, bytes: &[u8], out: &mut impl Sink) -> Res {
    let field = match status {
        401 => "www-authenticate",
        405 => "allow",
        _ => return Ok(()),
    };
    for record in Answers::new(bytes) {
        if let Rec::Pair(name, value) = record? {
            if name.eq_ignore_ascii_case(field) {
                out.pair(field, value)?;
            }
        }
    }
    Ok(())
}

/// Borrows the retained request body, preferring the zero-copy held slice when present.
fn body_slice<'a>(held: Option<&'a Held>, owned: &'a [u8]) -> &'a [u8] {
    held.map_or(owned, Held::get)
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
        for record in Answers::new(bytes) {
            match record? {
                Rec::HeadStatus(status) => head.status = status,
                Rec::Pair(name, value) => {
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
fn decline(out: &mut impl Sink, why: &str) -> Res {
    out.attempt(plane::ATT_DECLINE, plane::FC_PROTOCOL, 0, why)?;
    Ok(())
}

/// The status and text of the one REFUSAL record core handed over (render's arg, or P_EXHAUSTED's).
fn refusal_of(bytes: &[u8]) -> Res<(u16, &str)> {
    for record in Answers::new(bytes) {
        if let Rec::Refusal { status, text, .. } = record? {
            let text = core::str::from_utf8(text).map_err(|_| {
                Fail::refused_because(refused::R_INVALID, "a refusal's text is not UTF-8")
            })?;
            return Ok((u16::try_from(status).unwrap_or(500), text));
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
    out: &mut Out,
    model: Option<&str>,
    facts: &decision::RequestFacts<'_>,
    text_complete: bool,
    turn: &[u8],
) -> Res {
    if let Some(model) = model {
        out.fact_text(fact::PJ_MEMBER, model)?;
    }
    out.fact(fact::PJ_TOTAL_CHARS, facts.chars() as u64)?;
    out.fact(fact::PJ_STREAM, 0)?;
    out.fact(fact::PJ_TEXT_COMPLETE, u64::from(text_complete))?;
    out.conversation(turn)?;
    Ok(())
}

/// The one turn of a projected request, in `bytes`: the request document as the caller's text,
/// refused where it would outgrow `limit`.
fn bounded_projection(body: &[u8], limit: usize, bytes: &mut Vec<u8>) -> decision::Result<()> {
    const HEAD: &[u8] = br#"{"messages":[{"role":"user","content":"#;
    const TAIL: &[u8] = b"}]}";
    // Without JSON escapes, escaping preserves or expands each byte, and `quoted` writes two quotes.
    const OVERHEAD: usize = HEAD.len() + TAIL.len() + 2;
    if OVERHEAD > limit {
        bytes.clear();
        return Err(decision::OUTPUT_TOO_LARGE);
    }
    let has_escape = memchr::memchr(b'\\', body).is_some();
    let minimum = body.len().checked_add(OVERHEAD);
    if !has_escape && !minimum.is_some_and(|len| len <= limit) {
        bytes.clear();
        return Err(decision::OUTPUT_TOO_LARGE);
    }

    // Leave room for common JSON escapes while respecting the projection limit.
    let target = minimum.unwrap_or(limit).saturating_add(5).min(limit);
    bytes.reserve(target.saturating_sub(bytes.len()));
    let mut out = decision::Output::new(bytes, limit);
    out.raw(HEAD);
    out.quoted(|put| {
        let mut at = 0;
        while let Some(open) = memchr::memchr(b'"', &body[at..]).map(|n| at + n) {
            let Some(end) = busbar_plugin_sdk::json::past_string_body(body, open + 1) else {
                break;
            };
            put(&body[at..open]);
            doc::put_string_bytes(doc::Unescaped::of(&body[open..end]), put);
            at = end;
        }
        put(&body[at..]);
    });
    out.raw(TAIL);
    out.finish()
}

#[cfg(test)]
#[path = "tests/plane.rs"]
mod tests;
