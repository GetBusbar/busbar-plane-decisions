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

use serde::Deserialize;

use busbar_contract::config::{ModelCfg, UpstreamCreds};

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
    #[cfg_attr(not(test), allow(dead_code))]
    pub hooks: Vec<String>,
    /// The reserved upstream-credential override: `own` (this deployment's own credential, the
    /// default) or `passthrough` (relay the caller's). `None` means inherit whatever the
    /// deployment-wide default is.
    ///
    /// The kernel reads it off the folded section; the door never does.
    #[serde(default)]
    #[cfg_attr(not(test), allow(dead_code))]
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
pub const PROTOCOL_NANOJEV: &str = "nanojev";

/// Every dialect this plane speaks, in its dialect-index order.
pub const PROTOCOLS: &[&str] = &[PROTOCOL, PROTOCOL_NANOJEV];

/// The top-level config key whose presence declares this plane.
pub const SECTION: &str = "decisions";

#[cfg(test)]
#[path = "tests/config.rs"]
mod tests;
