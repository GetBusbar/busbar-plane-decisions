// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Decisions plane `Plugin` and `Plane` implementations.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Mutex;

use busbar_plugin_sdk::host::level;
use busbar_plugin_sdk::plane;
use busbar_plugin_sdk::typed::plane::{
    Answer as Rec, Answers, Body, Items, Out, Piece, Plane, Req, Res, Sink, Staged, Target,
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

// RouteRec method bits decoded by the loader's plane adapter.
const METHOD_POST: u32 = 1 << 2;
const METHOD_GET: u32 = 1;

const METHODS: u64 = plane::M_REQUEST
    | plane::M_UPSTREAM
    | plane::M_PIECE
    | plane::M_END
    | plane::M_REWRITE
    | plane::M_RENDER;

pub(crate) const FOREIGN_DIALECT: &str = "the member speaks a dialect the decisions plane does not";

/// Opened decisions plane instance holding catalog metadata and per-instance diagnostic state.
#[derive(Debug, Default)]
pub struct Decisions {
    catalog: listing::Catalog,
    // Warn once per (dialect, member) for recurring unreadable usage; log at debug thereafter.
    unreadable: Mutex<BTreeSet<(u32, &'static str)>>,
    listing: Mutex<Vec<u8>>,
}

impl Decisions {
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
        // Take and return the buffer so concurrent listing renders do not serialize on formatting.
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

    fn first_unreadable(&self, dialect: u32, member: &'static str) -> bool {
        self.unreadable
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((dialect, member))
    }
}

/// Per-request session state for the decisions plane.
#[derive(Debug, Default)]
pub struct Session {
    dialect: u32,
    classification: Option<classify::Request>,
    body: Vec<u8>,
    /// Present for `jev` multipart requests; `None` when `body` is raw JSON.
    form: Option<crate::dialect::Form>,
    named: Option<ModelRead>,
    model_at: Option<At>,
    caller: RelayedFields,
    far_dialect: u32,
    far_answer: Answer,
    reading: FarEndReading,
    status: Option<u32>,
    classified: Vec<u8>,
    overflow: bool,
    encoded: Vec<u8>,
    candidate_preparation: CandidatePreparation,
    retry_after: Vec<u8>,
    status_fields: StatusFields,
}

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
    Prepared,
}

impl CandidatePreparation {
    fn record_decline(&mut self, why: &'static str) {
        if !matches!(self, Self::Prepared) {
            *self = Self::Declined(why);
        }
    }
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

    fn check(_cx: Ctx<'static>, settings: &[u8], _ends: &mut Endpoints<'_>) -> Result<(), Fail> {
        settings::judge(settings)
    }

    fn describe(d: &mut Describe<'_>) {
        d.root_term(ROOT_TERM);
        for (id, path, ..) in crate::dialect::ROUTES {
            d.route(*id, METHOD_POST, 0, path, CALLER_HOLDER);
            DECISION.state(d, *id);
            // Render all refusals (including unverified 401s) in the route dialect's error envelope.
            d.refusal_envelope(*id);
        }
        for (id, path) in listing::ROUTES {
            d.route(id, METHOD_GET, plane::ROUTE_CATALOG, path, CALLER_HOLDER);
            LISTING.state(d, id);
            d.refusal_envelope(id);
        }
        for word in crate::dialect::DIALECTS {
            d.provider_protocol(word);
        }
        for (index, word) in (0u32..).zip(crate::dialect::DIALECTS) {
            let (style, settings) = cold::protocol_auth(index, word);
            d.protocol_auth(word, style, &settings);
        }
        d.provider_schema(PROVIDER_SCHEMA);
        d.upstream_path(MEMBER_PATH);
        for &(slot, word) in METRIC_WORDS {
            d.metric_label(slot, word);
        }
        for class in tail::BILLABLE_CLASSES {
            d.ledger(class);
        }
        d.ledger_sum(tail::TOKENS_SUM, &tail::TOKEN_CLASSES);
        // Restrict hook rewrites to `messages` so core rejects any other rewrite key.
        plane::rewrite_key(d, "messages");
        for name in HEAD_READ {
            plane::head_read(d, name);
        }
    }
}

pub(crate) const DECISION: crate::route_record::Admission =
    crate::route_record::Admission::walk(ROOT_TERM);

pub(crate) const LISTING: crate::route_record::Admission =
    crate::route_record::Admission::listing(ROOT_TERM);

pub(crate) const ROOT_TERM: &str = "decisions";

const MEMBER_PATH: &str = "/models/*";

const METRIC_WORDS: &[(&str, &str)] = &[
    ("member_set_label", "pool"),
    ("member_label", "model"),
    ("noun.member", "model"),
    ("noun.members", "models"),
];

// Empty closed schema causes core to build a provider catalog while rejecting plane-unknown keys.
const PROVIDER_SCHEMA: &str = r#"{"type":"object","additionalProperties":false,"properties":{}}"#;

// `CALLER_HOLDER`: credential holder verified by core.
const CALLER_HOLDER: u32 = 1;

/// Emits one `LEDGER` row per non-zero count in micro-units and at most one `LEDGER_UNREAD` marker.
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
        // Treat totals overflowing the signed 64-bit ledger column as unread.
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

    fn request(&self, _cx: Ctx, req: &Req, body: Body, out: &mut Out) -> Res<Session> {
        let Some((dialect, op)) = driven::route_of(req.route()) else {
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
        // Multipart forms are valid only on non-classify decision routes; reject unreadable forms with 422.
        let has_attachments = if op != ops::OP_CLASSIFY {
            let types = req
                .headers()
                .filter(|(name, _)| name.eq_ignore_ascii_case(FIELD_CONTENT_TYPE))
                .map(|(_, value)| value);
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
        // Build and bound-check the hook projection before emitting FORWARD.
        let projected = req.flags() & plane::RQ_PROJECT != 0;
        if projected {
            let limit = rules.bound.unwrap_or(usize::MAX);
            if let Err(why) = bounded_projection(facts.document, limit, &mut session.encoded) {
                respond_local(out, dialect, 400, why)?;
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

    fn upstream(&self, _cx: Ctx, s: &mut Session, target: &Target, out: &mut Out) -> Res {
        let Some((dialect, request)) = driven::dialect_of(target.protocol())
            .and_then(|d| driven::attempt_request(d).map(|r| (d, r)))
        else {
            return decline(out, FOREIGN_DIALECT);
        };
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
        let upstream = target.member();
        let upstream = (!upstream.is_empty()).then_some(upstream);
        let translated = match &s.classification {
            Some(request) => Some(crate::dialect::classify_request(
                dialect,
                request,
                upstream,
                &mut s.encoded,
            )),
            None => {
                crate::dialect::write_request(dialect, &s.body, target.member(), &mut s.encoded)
            }
        };
        if let Some(Err(why)) = translated {
            s.encoded.clear();
            s.candidate_preparation.record_decline(why);
            return decline(out, why);
        }
        let routed = if translated.is_none() && s.model_at.is_some() {
            match crate::dialect::routed_parts(dialect, &s.body) {
                Ok(parts) => parts,
                Err(why) => {
                    s.candidate_preparation.record_decline(why);
                    return decline(out, why);
                }
            }
        } else {
            None
        };
        s.far_dialect = dialect;
        s.far_answer = crate::dialect::answer(dialect);
        s.reading = FarEndReading::for_dialect(dialect);
        s.status = None;
        s.classified.clear();
        s.overflow = false;
        s.retry_after.clear();
        s.status_fields = StatusFields::default();

        let base = target.base_path().trim_end_matches('/');
        out.method(request.verb)?;
        out.path_parts(&[base.as_bytes(), request.target.as_bytes()])?;
        for (name, value) in request.fields {
            // Preserve the caller's multipart Content-Type (and boundary) for form requests.
            let value = match &s.form {
                Some(form) if name == FIELD_CONTENT_TYPE => form.content_type.as_slice(),
                _ => value,
            };
            out.pair(name, value)?;
        }
        // Forward caller headers only on direct relays, never on translated or classify requests.
        if translated.is_none() {
            for (name, value) in s.caller.iter() {
                if let Ok(name) = core::str::from_utf8(name) {
                    out.pair(name, value)?;
                }
            }
        }
        if translated.is_some() {
            out.up_body(&s.encoded)?;
        } else if let Some(parts) = routed {
            out.up_body_parts(&parts)?;
        } else if let Some(parts) = request::splice_parts(
            &s.body,
            s.named.as_ref().zip(s.model_at),
            upstream,
            &mut s.encoded,
        ) {
            out.up_body_parts(&parts)?;
        } else {
            out.up_body(&s.body)?;
        }
        s.candidate_preparation = CandidatePreparation::Prepared;
        Ok(())
    }

    fn piece(&self, cx: Ctx, s: &mut Session, piece: Piece, out: &mut Out) -> Res {
        let Piece {
            from,
            exchange,
            flags,
            bytes,
        } = piece;
        match from {
            plane::FROM_UPSTREAM if exchange == 0 => self.far_end(cx, s, flags, bytes, out),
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

    fn end(&self, _cx: Ctx, _s: Session, _out: &mut Out) -> Res {
        Ok(())
    }

    fn rewrite(&self, cx: Ctx, s: &mut Session, conversation: &[u8], _out: &mut Out) -> Res {
        let routed = match &s.named {
            Some(ModelRead::Text(name)) => name.as_str(),
            _ => "",
        };
        let mut scratch = doc::Scratch::default();
        // Rewrite only the JSON request part of a multipart form, keeping attachments untouched.
        let document = s
            .form
            .as_ref()
            .map_or(&s.body[..], |form| form.document(&s.body));
        match driven::rewritten_read(
            document,
            s.named.as_ref(),
            conversation,
            routed,
            &mut scratch,
        ) {
            Ok(Some(driven::Rewrite::Replaced)) => {
                if let Some(limit) = crate::dialect::request(s.dialect).bound {
                    decision::document(&scratch.out, limit)
                        .map_err(|why| Fail::refused_because(refused::R_INVALID, why))?;
                }
                // Validate the rewritten classification before mutating session state.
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
    fn far_end(&self, cx: Ctx, s: &mut Session, flags: u32, bytes: &[u8], out: &mut Out) -> Res {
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
            // A provider non-success ends target selection; buffered routes validate before responding.
            if let Some(class) = failure_class(head.status) {
                out.attempt(plane::ATT_RELAY, class, head.retry_after_s, "")?;
            }
            if s.classification.is_none() && !s.far_answer.rendered {
                out.respond(head.status, 0)?;
                if let Some(content_type) = head.content_type {
                    out.pair(FIELD_CONTENT_TYPE, content_type)?;
                }
                if s.far_answer.relays_wait {
                    if let Some(wait) = head.retry_after {
                        out.pair(crate::codec::FIELD_RETRY_AFTER, wait)?;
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
            self.finish(cx, s, cut, out)?;
        }
        Ok(())
    }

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
            out.body(bytes)?;
        }
        Ok(())
    }

    fn finish(&self, cx: Ctx, s: &mut Session, cut: bool, out: &mut Out) -> Res {
        let mut unreadable = None;
        // Cut answers bill counts read whole and mark hidden counts `LU_TRUNCATED`, never silent zero.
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
                out.respond(status, 0)?;
                out.pair(FIELD_CONTENT_TYPE, CONTENT_TYPE_JSON)?;
                out.body(&s.encoded)?;
            }
            out.end()?;
        }
        // Unreadable or missing required counts are never floored; emit one `LEDGER_UNREAD`.
        state_counts(out, counts, unreadable.is_some() || hid, cut)?;
        if let Some((pointer, refused)) = unreadable {
            self.unreadable_count(cx, s, pointer, refused, out)?;
            // Audit each refused measurement individually while keeping `LEDGER_UNREAD` single.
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
        let result = if s.overflow {
            Err("provider decision response exceeds byte limit")
        } else if (200..300).contains(&status) {
            crate::dialect::read_answer(s.far_dialect, &s.body, &s.classified, &mut s.encoded)
        } else {
            translated_error(s.dialect, status, &s.classified, &mut s.encoded)
        };
        if let Err(why) = result {
            // `finish` emits END, so write only the bounded error body here.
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
            if !(200..300).contains(&status) && !s.retry_after.is_empty() {
                out.pair(crate::codec::FIELD_RETRY_AFTER, &s.retry_after)?;
            }
            out.staged(&s.status_fields.0)?;
            out.body(&s.encoded)?;
        }
        Ok(())
    }
}

type FarError<'a> = (Option<Cow<'a, str>>, Cow<'a, str>);

// Extracts `(string_code, message)` from `{"error": {"message": ..., "code"?: ...}}`; numeric codes are ignored.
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

fn translated_error(
    dialect: u32,
    status: u32,
    reply: &[u8],
    encoded: &mut Vec<u8>,
) -> decision::Result<()> {
    let (code, words) = far_error(reply)?;
    let status = u16::try_from(status).unwrap_or(502);
    let mut put = decision::Output::new(encoded, decision::REPLY_LIMIT);
    crate::dialect::error_body(dialect, status, code.as_deref(), &words, &mut |p| {
        put.raw(p)
    });
    put.finish()
}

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

const fn shifted(at: At, offset: usize) -> At {
    At {
        start: at.start + offset,
        end: at.end + offset,
    }
}

struct Head<'a> {
    status: u32,
    content_type: Option<&'a [u8]>,
    retry_after_s: u64,
    retry_after: Option<&'a [u8]>,
}

impl<'a> Head<'a> {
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

fn decline(out: &mut Out, why: &str) -> Res {
    out.attempt(plane::ATT_DECLINE, plane::FC_PROTOCOL, 0, why)?;
    Ok(())
}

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
#[path = "tests/plane.rs"]
mod tests;
