# busbar-plane-decisions

`busbar-plane-decisions` is Busbar's decisions plane. It routes each decision request by its `model` to a decision provider, and Busbar governs and meters that request like any other. The plane is linked into the default Busbar 1.6.0 distribution. In core-only builds, you can load it as a signed drop-in plugin instead.

| Kind | Module / Alias | Crate | Busbar | License |
|---|---|---|---|---|
| `plane` | `decisions` | `busbar-plane-decisions` (logic, linked) · `busbar-plane-decisions-plugin` (drop-in cdylib) | 1.6.0 | Apache-2.0 |

[Busbar](https://github.com/GetBusbar/busbar) · [Plugin Guide](https://github.com/GetBusbar/busbar/blob/main/docs/plugins.md) · [Decisions guide](docs/decisions.md)

## Overview

One source produces two artifacts. The `busbar-plane-decisions` rlib holds the plane and its `PLUGIN` header. A Busbar build that links the rlib registers `PLUGIN` as a compiled-in row and exports no symbol. The `busbar-plane-decisions-plugin` cdylib, built with `--features dropped-in`, exports the same header as its single symbol, `busbar_plugin`. The plane has no product features, so the linked plane and the drop-in plane are identical.

| Dialect | Ingress | Behavior |
|---|---|---|
| `jev` | `POST /v1/systemone` | Native relay to `jev` (JSON or `multipart/form-data`, where the first part named `request` holds JSON and images travel in named parts). Cross-translates through the canonical decision IR to `nanojev`, `openai-decisions`, and `gemini-decisions`. |
| `nanojev` | `POST /api/evaluate` | Native relay to `nanojev` (stripping the routing `model` field). Cross-translates single-state requests through the canonical decision IR to `jev`, `openai-decisions`, and `gemini-decisions`. |
| `openai-decisions` | `POST /v1/decisions` | Native relay to `openai-decisions`. Cross-translates through the canonical decision IR to `gemini-decisions`, `jev`, and `nanojev`. |
| `gemini-decisions` | `POST /v1/decisions` | Upstream target (`POST /v1beta/decisions`) reachable from `POST /v1/decisions`, `POST /v1/systemone`, `POST /api/evaluate`, and `POST /busbar/decisions/v1/classify`. This is not a generic Gemini text-generation profile. |
| all four | `POST /busbar/decisions/v1/classify` | Versioned text classification (`classify_v1`). See [Versioned text classification](#versioned-text-classification). |

- **Scope:** The plane maps the protocol and nothing else. It declares its routes, dialects and billable classes. It holds no credential, because credentials come from the provider's `auth` binding in core.
- **Routing:** The plane reads the request body for its model and asks core to forward the request to that model. Core selects the provider, prices the plane's classes and relays the credential. If the upstream returns an HTTP non-success, target selection ends there: core does not retry on another target, and no usage is charged.
- **Native relays:** For Jev and OpenAI, Busbar rewrites the top-level `model` to the configured `upstream_model`. For NanoJev, Busbar uses `model` for routing and sends only `states` upstream. A bound request-stage hook can replace the JSON document. In a multipart Jev request, both edits apply to the `request` part, and image parts pass through unchanged. Opaque numbers in native bodies keep their original spelling.
- **Caller headers:** Core lends the plane only the headers it states: `accept`, `content-type`, `user-agent`, `openai-*`, `x-stainless-*`, `x-goog-*`, `typesafe-danger-zone-images` and `typesafe-danger-zone-long-context`. They go only to an upstream that speaks the caller's own protocol. TypeSafe requires `TypeSafe-Danger-Zone-Images: true` on requests with images or `box` questions, so the caller must send it.
- **Listener:** Decisions traffic is served on Busbar's root data listener (`listen`). The plane opens no listener of its own.
- **State:** The plane holds no data.

### Billing

The legacy dialects bill in four classes: `decision`, `request`, `input_tokens` and `output_tokens`.

- **Jev** reads `usage.units` and the usage's token counts.
- **NanoJev** reads `execution.states`.
- **Request fee:** Each completed, successful upstream answer counts one `request` fee unit.
- **Caller disconnect:** When the caller leaves after the upstream has started to answer, the counts already read are billed without the `request` fee. A successful answer whose billed counts were not all read is marked usage-unread as truncated.
- **Count format:** Reported counts are exact non-negative decimals. A fractional count such as `2.5` bills in exact micro-units.
- **Missing decision count:** A successful answer without a decision count is relayed unchanged and bills no decision. It is marked usage-unread, with no floor and no estimate.
- **Jev token-only answers:** A Jev success that states both `input_tokens` and `output_tokens` but no `usage.units` is the exception. The far end declares no decision count, so the answer bills its tokens and the `request` fee and is not marked usage-unread.
- **Classification:** The same rules apply to classification over these dialects.
- **NanoJev warnings:** A missing NanoJev count, or a success body that is not an object, also raises a usage warning.

`openai-decisions` bills only `usage.input_tokens` and `usage.output_tokens`, as exact non-negative integers. For `gemini-decisions` accounting, see [Gemini Decision 1 inline compatibility](#gemini-decision-1-inline-compatibility).

## Configuration (Busbar 1.6.0)

The plane is linked into the default Busbar 1.6.0 binary. It stays off unless the deployment writes a `decisions:` section.

The plane has no settings of its own. Core reads and validates the values of the section's members, selects the provider for the model the plane names, prices the plane's classes and relays the credential.

```yaml
decisions:
  models:
    verdicts:
      provider: my-jev-provider          # a provider entry; base_url and auth are set on the provider
    gemini-verdicts:
      provider: google                   # provider origin https://generativelanguage.googleapis.com
      protocol: gemini-decisions         # overrides the provider's protocol for this model
      upstream_model: gemini-decision-1  # far-end model id spliced into the upstream call
```

- **Provider:** Every model must name a `provider:` entry. Set connection fields such as `base_url` and `auth` on that provider.
- **Protocol:** A model's optional `protocol` overrides the provider's protocol. Without an override, core uses the provider's protocol. The resolved dialect must be `jev`, `nanojev`, `gemini-decisions` or `openai-decisions`.

### Section vocabulary

The plane's settings check accepts an empty bag or a single JSON object. It refuses any member name outside the following vocabulary and reports the unknown name. Core validates the values, and core decides which of these words a deployment may write in YAML.

| Member | Recognized by the plane | Notes |
|---|---|---|
| `models` | yes | Map of model name to member. See the member keys below. |
| `hooks` | yes | Request-stage hooks, owned by core. |
| `catalog` | yes | The plane reads catalog descriptions and release dates for model listings. |
| `upstream_credentials` | yes | Owned by core. |
| `rate_card` | yes | Owned by core. Prices the plane's classes. |
| `fees` | yes | Owned by core. |
| `public_url` | yes | Recognized by the plane. Core validates its value. |
| `ingress` | yes (legacy word) | Core refuses a `decisions.ingress` block at load, because decisions traffic is served on the root listener. |

The plane owns these keys on each entry of `models`. Connection and capacity keys belong to core.

| Member key | Meaning |
|---|---|
| `upstream_model` | The model id sent upstream when it differs from the model's name. If absent, the name is sent. |
| `default_max_tokens`, `reasoning`, `prompt_caching` | Accepted and not read by this plane. These keys were accepted on a model before, so a config that carries them keeps loading. |

### Core-only builds (signed drop-in)

In a core-only build, enable plugin loading and place the signed `busbar-plane-decisions-plugin` tarball in the plugin directory. The `decisions:` section is the same as above.

```yaml
plugins:
  enabled: true
  dir: plugins
```

## Upgrading from 1.5.5

- **No data migration:** The plane opens on any existing settings bag that is one JSON object, and it writes nothing back. It holds no data, so there is nothing to convert, and rolling back requires no data step.
- **Legacy model keys:** Models that carry `default_max_tokens`, `reasoning` or `prompt_caching` still load. The plane accepts these keys and ignores them.
- **`decisions.ingress`:** The plane still recognizes this legacy word, but core refuses it at load. Remove the block and serve decisions traffic on the root data listener (`listen`).
- **Recognized members:** Keep any other recognized member (`models`, `hooks`, `catalog`, `upstream_credentials`, `rate_card`, `fees`, `public_url`). A misspelled member is refused by name instead of opening as an empty map.
- **Existing behavior:** Jev and NanoJev ingress behavior is unchanged.

## Diagnostics

The plane declares no error number of its own.

- **Unreadable usage warnings:** When a success's usage count cannot be read, the plane logs it as a benign-recurring event. Each plane instance warns once per dialect and member, then logs later occurrences at debug level.
- **`null` counts:** Jev and NanoJev treat a `null` count as absent.
- **Missing decision count:** A missing decision count on a successful upstream answer bills no decision. The answer is marked usage-unread, with no floor and no estimate.
- **Refused legacy counts:** A present but unreadable legacy count produces an audit row `usage.count_refused`. Examples are a string, a negative number, a number finer than a micro-unit, or one spelled in more than 31 bytes. Unreadable counts are excluded from billing, and nothing substitutes for an absent decision count. Each refused count gets its own audit row. A native token count whose micro-unit total exceeds the ledger column is refused the same way.
- **Gemini:** Missing Gemini usage remains unknown and raises a measurement diagnostic. Valid sibling token counts still settle.

## Gemini Decision 1 inline compatibility

### Setup

1. Point the model's `provider:` at a provider whose origin is `https://generativelanguage.googleapis.com`.
2. Set `protocol: gemini-decisions`, either on the provider or as the model's override.
3. Set `upstream_model: gemini-decision-1` on the model.

Core owns selection, origin policy, credentials, admission, quota and pricing. The plugin declares Google's upstream route, `POST /v1beta/decisions`. It never reads a key and makes no HTTP calls of its own. The key travels as the provider's `auth` binding states; for Google, that is `style: api-key` with `header: x-goog-api-key`. A caller cannot override the origin or the credential in the request.

```json
{"model":"your-configured-alias","input":"The parcel arrived broken.","questions":[{"name":"damaged","type":"predicate","instructions":"Does the customer report damage?"}]}
```

### Request checks

Before selecting a provider for `POST /v1/decisions`, Busbar requires all of the following. These checks apply to both Gemini translation and the native OpenAI relay.

- Valid JSON within 32 MiB.
- A maximum nesting depth of 100.
- Unique keys in every object.
- A nonempty top-level `model` string.

The legacy `jev` and `nanojev` ingresses state no byte bound. Their JSON document is read to a nesting depth of 128, and a body nested deeper is refused as one that does not parse.

### OpenAI relay

For an `openai-decisions` member (provider origin `https://api.openai.com`), Busbar relays the request to OpenAI's own `POST /v1/decisions`.

- **Request body:** Preserved, apart from the configured `model` splice and any bound request-stage hook rewrite.
- **Response:** Keeps its body and status. A `Retry-After` header of up to 128 bytes is relayed.
- **Billing:** Only `usage.input_tokens` and `usage.output_tokens`, as exact non-negative integers.

### Supported subset

**Questions and answers**

- The question array accepts predicates, choices with distinct boolean or string values, and scores with labelled levels.
- The response array preserves question order, repeated or omitted names, typed choice values and score labels.
- Busbar validates native `noul`, choice and score results before it sends a success body.
- Choice and score answers include the provider's confidence values.

**Input and media**

- Input can be text, or ordered user messages that contain text and inline image parts.
- Top-level `audio` and `videos` accept base64 data URLs or `{content_type,base64}` objects. A data URL may carry media-type parameters, as in `data:audio/webm;codecs=opus;base64,...`; the parameters are dropped. Audio, then video, follows the input parts.

**Limits**

| Item | Limit |
|---|---|
| Questions | 128 (applies to every cross-dialect translation pair) |
| Choices per question | 2–255 |
| Score levels | 2–10 |
| Images | 16 |
| Audio clips | 4 |
| Videos | 2 |
| Aggregate decoded inline media | 20 MiB |
| Encoded upstream request | 32 MiB |
| Upstream or normalized response | 4 MiB |

Google enforces actual media validity, dimensions, duration and context tokens. Configured host bounds may be smaller than these limits.

**Accepted MIME types for inline media**

| Media | Accepted MIME types |
|---|---|
| Image | `image/png`, `image/jpeg`, `image/webp`, `image/heic`, `image/heif`, `image/gif`, `image/bmp`, `image/tiff` |
| Audio | `audio/wav`, `audio/mp3`, `audio/mpeg`, `audio/aiff`, `audio/aac`, `audio/ogg`, `audio/flac`, `audio/m4a`, `audio/opus`, `audio/webm`, `audio/l16`, `audio/alaw`, `audio/mulaw` |
| Video | `video/mp4`, `video/mpeg`, `video/mpg`, `video/mov`, `video/avi`, `video/webm`, `video/wmv`, `video/x-flv`, `video/3gpp` |

**Unsupported**

Gemini translation explicitly does not support:

- Remote media and PDFs.
- Box questions.
- Non-user roles and tool or history blocks.
- Streaming, caching and generation options.

The translator rejects unsupported fields before egress.

### Errors

When the plane renders a local `/v1/decisions` error, the body contains an `error` object with `type`, `code`, `message` and `param`. The host handles `401` authentication refusals.

A Gemini non-success keeps its upstream status when all of the following hold:

- The body is valid JSON within the size and depth limits.
- Every object in the body has unique keys.
- `error.message` is a string.
- The rendered OpenAI-style error fits the 4 MiB response limit.

The caller then receives the body as an OpenAI-style `error` object. Its `code` is Gemini's string `error.code` (otherwise `null`), and `error.message` is unchanged.

The following headers are relayed with a preserved response:

- **`Retry-After`:** Only when the provider supplies a nonempty value of at most 128 bytes.
- **`WWW-Authenticate` (401) and `Allow` (405):** Any such fields that the provider connection delivers.

Malformed or oversized Gemini responses become bounded 502 errors. Gemini confidence must match the winning probability within 0.005, using `max(noul, 1 - noul)` for predicates. Choice and score probabilities must sum to one within 0.01. The choice must be a most likely option. Where several options tie, any of them is accepted, because a near-tie rounded for display reports equal numbers. A score must match the probability-weighted level within display rounding. A token count beyond OpenAI's int32 range is left out of the translated `usage`, and the ledger still bills it. Known usage from an upstream success still settles.

### Cross-dialect N-to-M translation

Any native decision ingress (`POST /v1/systemone`, `POST /api/evaluate`, `POST /v1/decisions`) can route to any configured decision backend (`jev`, `nanojev`, `openai-decisions`, `gemini-decisions`):

- **Zero-overhead native fast path:** When the ingress wire matches the upstream dialect (`jev -> jev`, `nanojev -> nanojev`, `openai-decisions -> openai-decisions`), Busbar relays the request and response bytes directly without IR translation.
- **Canonical decision IR:** All other `(ingress, target)` pairs translate through one borrowed canonical IR (`ingress -> IR -> target` on requests, `target -> IR -> ingress` on responses), preserving exact question semantics (predicate/noul/boolean, choice, score), option IDs, probability distributions, and reported confidence.
- **Fail-closed on untranslatable features:** Features a target backend cannot represent are refused before egress with HTTP 400 in the caller's error envelope and zero charge:
  - Requests with more than 128 questions across any translated pair (native relays impose no 128-question cap).
  - Jev multipart binary attachments, JSON `assets`, and `box` questions when targeting non-Jev backends.
  - Jev 1-option choices or 1-level scores when targeting backends requiring at least 2 options/levels.
  - NanoJev multi-state batches (`states.len() > 1`) when targeting single-state backends (`jev`, `openai-decisions`, `gemini-decisions`).
  - OpenAI `input_image`, `audio`, and `videos` inputs when targeting `jev` or `nanojev`.
  - Upstream `refusal` answers, malformed distributions, or mismatched answer counts become bounded 502 errors rather than fabricated probabilities.
- **NanoJev confidence:** NanoJev reports no confidence, and the `jev` and `openai-decisions` answer schemas require one. A NanoJev choice or score translated to either carries the probability of the chosen option or level as its `confidence`. Do not read it as a calibrated confidence. The classify route returns `null` instead.
- **Rounded Jev probabilities:** TypeSafe documents probabilities that sum to approximately 1. A translated Jev choice or score is accepted when they sum to one within 0.01.
- **Token counts in translated answers:** TypeSafe's `usage` requires both `input_tokens` and `output_tokens`. A reported count is written as reported. A count the upstream did not report is written as `0`, so a `0` there can also mean "not reported". OpenAI-shaped translated answers write `usage` with `input_tokens_details` and `output_tokens_details`, using `0` for unreported counts or detail breakdowns, deriving `total_tokens` for Jev, and omitting counts beyond int32 or that contradict the provider's billing rule. The ledger marks an unread count on its own.
- **Exact upstream billing:** Cross-translated requests always meter the actual upstream dialect's billable classes (`decision`, `request`, `input_tokens`, `output_tokens`) from the raw upstream response.

### Accounting

- **Measured usage:** Only an exact integer `usage.total_input_tokens` and a zero `total_output_tokens` are measured, and `total_tokens` must agree with them.
- **Modality metadata:** Validated without billing tokens a second time.
- **No fabrication:** No Jev decision or request fee is created, and no token estimate is made.
- **Host configuration:** Operator rate cards and admission reservations remain host configuration.
- **Reference price:** Google's documented paid price on 16 November 2026 was USD 0.10 per million input tokens, with zero output tokens. This dated fact neither selects an account tier nor installs a price.

### References and scope

Primary contracts: [Google Decisions](https://aistudio.google.com/docs/decisions-api), [Google pricing](https://aistudio.google.com/docs/pricing#gemini-decision).

Tests use synthetic provider fixtures, not live credentials. The following remain separate work:

- Remote-image fetching.
- Adapters for other major providers.
- Release-bound capability publication.
- Assembled host admission and custody qualification.

An existing Jev-shaped endpoint is not provider certification.

## Versioned text classification

`POST /busbar/decisions/v1/classify` is a decisions-plugin operation (`classify_v1`). It is served whenever a decision model is configured. Normal authentication, model authorization, budgets and usage metering apply. The request document may be at most 64 KiB:

```json
{"version":1,"model":"classifier","messages":[{"role":"user","text":"Summarize this sentence"}],"tiers":[{"label":"easy","description":"Simple requests","examples":[]},{"label":"hard","description":"Requests requiring several reasoning steps","examples":[]}]}
```

**Request rules**

- **Message window:** At most 33 messages, using only user and assistant roles, and ending in a nonempty user message.
- **Tiers:** Each request names 2–32 distinct tiers.
- **Tier fields:** Each tier requires a nonempty `label` of at most 128 UTF-8 bytes and a nonempty `description`.

**Mapping by dialect**

| Target dialect | Provider request | Provider answer | Result schema |
|---|---|---|---|
| `jev` | Window as `state` and a Choice at `questions.complexity` | Choice at `answers.complexity` | `jev-choice-v1` |
| `nanojev` | One `states` item named `complexity`, with the window as JSON text and a Choice at `questions.complexity` | One `complexity` state whose `answers.complexity` is a Choice | `nanojev-choice-v1` |
| `openai-decisions` | Window as ordered input messages and one `complexity` choice question with tier labels as values | One choice answer naming a tier label | `openai-choice-v1` |
| `gemini-decisions` | User-only window in one text part and one choice question at `q000` with keyed criteria | Choice at `answers.q000` naming a criterion key, with confidence and probabilities | `gemini-choice-v1` |

**Gemini**

- The effective upstream model must be `gemini-decision-1`.
- A window that contains any assistant message is refused before egress.
- For a single user message, the text part contains that message.
- For multiple user messages, the text part contains a JSON object. Earlier messages go in the ordered `context` array, and the final message goes in `latest_user_request`.

**NanoJev**

The request contains only the `states` envelope.

**Result**

- The plane buffers at most 64 KiB of provider response.
- It returns `version`, `label`, `confidence`, `probabilities`, `source` and `schema`.
- Probability keys in the result are tier labels.
- Missing confidence and missing probabilities are represented as `null`.
- Jev and OpenAI report confidence when the provider supplies it. NanoJev always yields `null` confidence.
- Consumers should default to abstention when confidence is missing.

**Errors**

Upstream non-successes, unknown labels, invalid probabilities, unsupported response shapes and overflow produce a bounded 502 `classification_unavailable`. Readable usage from a successful upstream response still bills when normalization fails. The [Decisions guide](docs/decisions.md#versioned-text-classification) has the detailed mappings.

**Provider contracts**

- [TypeSafe System One API](https://docs.typesafe.ai/api/system-one)
- [NanoJev inference input and output implementation](https://github.com/TianyuCodings/NanoJev/blob/main/scripts/predict_toy_decisions.py)

Fixtures follow the Choice schemas inspected on 10 November 2026. Unsupported provider variants fail normalization.

**Integration coverage**

The assembled composition of LLM routing, the complexity hook and Decisions confidence routing loads other plugins, so it is tested in Busbar's integration suite rather than in this repository. Synthetic upstream answers cover normalization, absent grants, incomplete modality projection, independent child usage and authorized provider fallback. They make no claim about classifier quality.

## Building & Testing

The workspace has three members:

- `plane-decisions` (`busbar-plane-decisions`): the logic.
- `plane-decisions-plugin` (`busbar-plane-decisions-plugin`): the drop-in cdylib.
- `testing/conformance/capabilities`: conformance tooling that is never shipped.

The minimum Rust version is 1.98.

**Dependency access.** The only Busbar crate this workspace depends on is `busbar-plugin-sdk`. The root `Cargo.toml` declares it as a Git dependency pinned to the 1.6.0 SDK series. To build, you need read access to that Git source. A checkout without that access cannot resolve the SDK, so the build fails at dependency resolution. To run the plane without building it, use the default Busbar 1.6.0 distribution, where the plane is already linked, or a signed release tarball of the drop-in plugin.

Build the drop-in plugin:

```bash
cargo build --release --locked -p busbar-plane-decisions-plugin --lib --features dropped-in
```

Run the workspace tests (which exercise the linked plugin door in-process):

```bash
cargo test --release --workspace --locked
```

CI's `conformance-kind` suite loads the freshly built drop-in library above via `BUSBAR_PLUGIN_CDYLIB`.

The workspace tests include plain unit tests, the wire golden recorder and the `conformance_cli` test target. The test-only `golden` feature is enabled through dev-dependencies. Do not enable it in product builds.

Further documentation:

- [Decisions guide](docs/decisions.md)
- [External compatibility testing](testing/external-compatibility/README.md)
- [Contributing](CONTRIBUTING.md)
- [Security policy](SECURITY.md)
- [Code of conduct](CODE_OF_CONDUCT.md)

## License

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
