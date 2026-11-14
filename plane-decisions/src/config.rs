//! The typed shape of the `decisions:` config section.
//!
//! `DecisionsSection { models: Map<String, ModelCfg>, hooks, upstream_credentials, catalog }` reuses
//! [`busbar_contract::config::ModelCfg`] rather than a second model type, as `pools` does. The
//! section either parses or the whole document is refused, the same fail-closed posture
//! `deny_unknown_fields` gives every other section.
//!
//! ## Canonical shape
//!
//! ```yaml
//! decisions:
//!   models:
//!     jev: { provider: typesafe, upstream_model: jev-1.13.0 }
//! ```
//!
//! `jev` here is the busbar-facing model name a caller targets; `provider` names a `providers:`
//! entry (the transport-agnostic connection — base_url, error_map, credential ref); `upstream_model`
//! replaces the caller's top-level `model` value when the caller names one; omitted, the caller's
//! value is sent as written. A request naming no model routes to the dialect's one model and passes
//! unchanged; with several models of its dialect configured it is refused (`400`).
//!
//! ## Reserved sibling keys
//!
//! `hooks` and `upstream_credentials` are the two reserved members every model-serving section
//! carries alongside its `models` map. `hooks` is a list of names into the top-level `hooks:`
//! registry (this crate carries no `HookCfg` type of its own). `upstream_credentials` reuses
//! [`busbar_contract::config::UpstreamCreds`].
//!
//! ## Catalogue and ingress
//!
//! `catalog` is the per-model catalogue entry (`description`, `release_date`) the plane is
//! published with: each entry names a configured model, and neither of its words may be empty.
//! `ingress` is the host-owned listener block of the plane's inbound need ([`INGRESS`]): the
//! host validates it and binds it (absent, the plane is served on the data listener), so the
//! plane sets it aside unread before the section is typed.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Deserialize;

use busbar_contract::abi::plane::{PlaneOpenIn, CLAIM_EXACT};
use busbar_contract::abi::sdk::publish::{ClaimSpec, SnapshotSpec};
use busbar_contract::abi::sdk::Lent;
use busbar_contract::config::{ModelCfg, UpstreamCreds};

use crate::claims;
use crate::driven::{self, tail};

/// The `decisions:` section, typed.
///
/// `deny_unknown_fields`: a typo'd top-level member of `decisions:` must fail boot, not be silently
/// ignored — the same posture every other section in this workspace takes.
#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct DecisionsSection {
    /// The busbar-facing model names this deployment exposes on the decisions plane, each bound to a
    /// provider connection. May be absent or empty: a valid but inert configuration that serves no
    /// route, rather than a refusal.
    #[serde(default)]
    pub models: BTreeMap<String, ModelCfg>,
    /// The reserved hook-name list every section carries: the section-level attach. Each entry
    /// names a top-level `hooks:` registration; the kernel judges that the name resolves (boot and
    /// `--validate` refuse one that does not), resolves the hooks it names, and binds them to every
    /// decisions unit beside the deployment's global hooks, over the view this plane's `project`
    /// answers. The door never reads it itself.
    #[serde(default)]
    pub hooks: Vec<String>,
    /// The reserved upstream-credential override: `own` (this deployment's own credential, the
    /// default) or `passthrough` (relay the caller's). `None` means inherit whatever the
    /// deployment-wide default is.
    ///
    /// The kernel reads it off the folded section; the door never does.
    #[serde(default)]
    pub upstream_credentials: Option<UpstreamCreds>,
    /// The catalogue entry of each configured model, by its busbar-facing name. May be absent or
    /// empty; an entry naming no model under `models` is refused ([`DecisionsSection::judged`]).
    #[serde(default)]
    pub catalog: BTreeMap<String, CatalogEntry>,
}

/// One model's catalogue entry under `decisions.catalog`.
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CatalogEntry {
    /// What the model is, in the operator's words.
    pub description: String,
    /// When the model was released, as the operator states it.
    pub release_date: String,
}

impl DecisionsSection {
    /// The section, once its catalogue is judged: every entry names a configured model, and
    /// states a non-empty `description` and `release_date`.
    pub fn judged(self) -> Result<Self, String> {
        for (name, entry) in &self.catalog {
            if !self.models.contains_key(name) {
                return Err(format!(
                    "decisions.catalog.{name} names no model configured under decisions.models"
                ));
            }
            for (field, word) in [
                ("description", &entry.description),
                ("release_date", &entry.release_date),
            ] {
                if word.is_empty() {
                    return Err(format!(
                        "decisions.catalog.{name}.{field} must not be empty"
                    ));
                }
            }
        }
        Ok(self)
    }
}

/// The settings key of the plane's inbound need ([`crate::plane_door::NEEDS`]): the host-owned
/// listener block the host reads `listen`, `tls` and `max_conns` from. The plane never reads it.
pub const INGRESS: &str = "ingress";

/// The first of the two wire dialects this plane speaks ([`PROTOCOLS`]): `jev`, the hosted
/// provider's.
pub const PROTOCOL: &str = "jev";

/// The second wire dialect, `nanojev`, whose request spine differs from `jev`'s; its decision call
/// is `POST /api/evaluate`.
pub(crate) const PROTOCOL_NANOJEV: &str = "nanojev";

/// Every dialect this plane speaks, in its dialect-index order.
pub const PROTOCOLS: &[&str] = &[PROTOCOL, PROTOCOL_NANOJEV];

/// The top-level config key whose presence declares this plane.
pub const SECTION: &str = "decisions";

/// The settings blob read as the `decisions:` section; an empty blob is the empty section.
pub fn read_settings(settings: &[u8]) -> Result<DecisionsSection, String> {
    if settings.is_empty() {
        return Ok(DecisionsSection::default());
    }
    let mut value: serde_json::Value =
        serde_json::from_slice(settings).map_err(|e| e.to_string())?;
    let section = match value.as_object_mut() {
        Some(blob)
            if blob.contains_key(tail::SECTION_DECLARING)
                && blob.keys().all(|k| {
                    k == tail::SECTION_DECLARING || tail::SECTIONS_CONSUMED.contains(&k.as_str())
                }) =>
        {
            blob.remove(tail::SECTION_DECLARING)
                .unwrap_or(serde_json::Value::Null)
        }
        _ => value,
    };
    if section.is_null() {
        return Ok(DecisionsSection::default());
    }
    typed(section)
}

/// `validate`'s blob (`{<verb>: <section>}`), read at the `decisions:` section. An empty blob, or one that writes no
/// `decisions:`, is the empty section.
pub fn read_dealt(settings: &[u8]) -> Result<DecisionsSection, String> {
    let Some(section) =
        busbar_contract::abi::sdk::plane::dealt_section(settings, tail::SECTION_DECLARING)?
    else {
        return Ok(DecisionsSection::default());
    };
    typed(section)
}

/// The `decisions:` section's value, typed and its catalogue judged. The host-owned [`INGRESS`]
/// block is set aside unread first: the host validates and binds it.
fn typed(mut section: serde_json::Value) -> Result<DecisionsSection, String> {
    if let Some(blob) = section.as_object_mut() {
        blob.remove(INGRESS);
    }
    let section: DecisionsSection = serde_json::from_value(section).map_err(|e| e.to_string())?;
    section.judged()
}

/// One generation's snapshot for a section whose models are of `dialects`: the claims
/// [`driven::served_claims`] serves, each an exact target over the claim's transport, wearing its
/// own dialect for a refusal before `arrive`.
#[must_use]
pub fn snapshot_spec(dialects: &[u32]) -> SnapshotSpec {
    let claims = driven::served_claims(dialects)
        .map(|(verb, target, dialect)| ClaimSpec {
            refusal_dialect: u16::try_from(dialect).unwrap_or(0),
            ..ClaimSpec::new(verb, target, claims::TRANSPORT, CLAIM_EXACT)
        })
        .collect();
    SnapshotSpec {
        claims,
        ..SnapshotSpec::default()
    }
}

/// What a claimed arrival routes over: a model's name, its dialect, and its `upstream_model`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRoute {
    /// The configured name, shared: a unit `arrive` routes over it keeps it without a copy.
    pub name: Arc<str>,
    /// Its index in [`tail::DIALECTS`].
    pub dialect: u32,
    /// Its `upstream_model`.
    pub upstream: Option<Arc<str>>,
}

/// Every model's route under `section`: its dialect, its own `protocol` override or else its
/// provider's protocol (`protocols`, the provider facts the host handed at `open`).
pub fn routes(
    section: &DecisionsSection,
    protocols: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, ModelRoute>, String> {
    let routed = section
        .models
        .iter()
        .map(|(name, model)| {
            let protocol = model
                .protocol
                .as_deref()
                .or_else(|| protocols.get(&model.provider).map(String::as_str))
                .ok_or_else(|| {
                    format!(
                        "decisions.models.{name} names provider '{}', whose protocol the host did \
                         not state when the plane opened, and states no `protocol` of its own; the \
                         decisions plane speaks only: {}.",
                        model.provider,
                        tail::DIALECTS.join(", ")
                    )
                })?;
            Ok((
                name.clone(),
                ModelRoute {
                    name: Arc::from(name.as_str()),
                    dialect: dialect_named(name, protocol)?,
                    upstream: model.upstream_model.as_deref().map(Arc::from),
                },
            ))
        })
        .collect::<Result<_, String>>()?;
    Ok(routed)
}

/// Every model's own `protocol` override under `section` is a dialect this plane speaks
/// (`validate`, handed no provider facts: a provider's protocol is judged by the kernel against
/// the dialects the Statement states).
pub fn spoken_overrides(section: &DecisionsSection) -> Result<(), String> {
    section
        .models
        .iter()
        .filter_map(|(name, model)| model.protocol.as_deref().map(|p| (name, p)))
        .try_for_each(|(name, protocol)| dialect_named(name, protocol).map(drop))
}

/// The index of `protocol`, model `name`'s resolved one, in [`tail::DIALECTS`], or the refusal
/// naming the dialects the plane speaks.
fn dialect_named(name: &str, protocol: &str) -> Result<u32, String> {
    if let Some(dialect) = driven::dialect_of(protocol) {
        return Ok(dialect);
    }
    let words = format!(
        "decisions.models.{name} resolves to protocol '{protocol}', but the decisions plane \
         speaks only: {}.",
        tail::DIALECTS.join(", ")
    );
    Err(words)
}

/// One generation's snapshot for `section`'s `routes`: [`snapshot_spec`]'s claims for its models'
/// dialects, and every model it configures listed (the kernel scope-filters them; `/v1/models`
/// appends them), in ascending name order.
#[must_use]
pub fn generation_spec(routes: &BTreeMap<String, ModelRoute>) -> SnapshotSpec {
    let dialects: Vec<u32> = routes.values().map(|r| r.dialect).collect();
    let listed = routes.keys().cloned().collect();
    SnapshotSpec {
        listed,
        ..snapshot_spec(&dialects)
    }
}

/// Each provider's protocol, as the host stated it at `open` (`PlaneOpenIn::providers`), copied
/// once when the instance opens.
pub fn provider_protocols(input: &Lent<'_, PlaneOpenIn>) -> BTreeMap<String, String> {
    input
        .providers()
        .iter()
        .filter_map(|p| {
            Some((
                p.name().as_str().ok()?.to_string(),
                p.protocol().as_str().ok()?.to_string(),
            ))
        })
        .collect()
}

#[cfg(test)]
#[path = "tests/config.rs"]
mod tests;
