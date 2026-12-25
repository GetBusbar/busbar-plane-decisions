# Decisions: models, services, and usage

The decisions plane gives applications a stable model name for a decision service. Busbar applies caller authorization and usage controls, routes the request to the configured service, and records the service's reported usage. The upstream service supplies the decision.

<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 260" role="img" aria-label="Keep the model name; choose the decision service. The service supplies the decision. Busbar controls access, routing, and usage accounting." style="width:100%;height:auto;font-family:ui-sans-serif,system-ui,sans-serif">
<title>Keep the model name; choose the decision service</title><defs><marker id="decisions-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0 L10 5 L0 10 Z" fill="#a3e635"/></marker></defs>
<rect width="960" height="260" rx="12" fill="#111a2e"/><text x="32" y="38" fill="#e6edf7" font-size="20" font-weight="700">Keep the model name; choose the decision service</text>
<rect x="32.0" y="76" width="197.0" height="108" rx="10" fill="#1a2740" stroke="#2c3a52" stroke-width="2"/>
<text x="130.5" y="105" text-anchor="middle" fill="#e6edf7" font-size="17" font-weight="700">Your application</text>
<text x="130.5" y="133" text-anchor="middle" fill="#94a3b8" font-size="14">Named decision model</text>
<text x="130.5" y="154" text-anchor="middle" fill="#94a3b8" font-size="14">Native request</text>
<path d="M234.0 130 H258.0" stroke="#a3e635" stroke-width="2" marker-end="url(#decisions-arrow)"/>
<rect x="265.0" y="76" width="197.0" height="108" rx="10" fill="#1a2740" stroke="#a3e635" stroke-width="2"/>
<text x="363.5" y="105" text-anchor="middle" fill="#e6edf7" font-size="17" font-weight="700">Busbar</text>
<text x="363.5" y="133" text-anchor="middle" fill="#94a3b8" font-size="14">Authorize and route</text>
<text x="363.5" y="154" text-anchor="middle" fill="#94a3b8" font-size="14">Map upstream model</text>
<path d="M467.0 130 H491.0" stroke="#a3e635" stroke-width="2" marker-end="url(#decisions-arrow)"/>
<rect x="498.0" y="76" width="197.0" height="108" rx="10" fill="#1a2740" stroke="#2c3a52" stroke-width="2"/>
<text x="596.5" y="105" text-anchor="middle" fill="#e6edf7" font-size="17" font-weight="700">Decision service</text>
<text x="596.5" y="133" text-anchor="middle" fill="#94a3b8" font-size="14">Compute the answer</text>
<text x="596.5" y="154" text-anchor="middle" fill="#94a3b8" font-size="14">Report usage</text>
<path d="M700.0 130 H724.0" stroke="#a3e635" stroke-width="2" marker-end="url(#decisions-arrow)"/>
<rect x="731.0" y="76" width="197.0" height="108" rx="10" fill="#1a2740" stroke="#2c3a52" stroke-width="2"/>
<text x="829.5" y="105" text-anchor="middle" fill="#e6edf7" font-size="17" font-weight="700">Ledger</text>
<text x="829.5" y="133" text-anchor="middle" fill="#94a3b8" font-size="14">Decision units</text>
<text x="829.5" y="154" text-anchor="middle" fill="#94a3b8" font-size="14">Reported tokens</text>
<text x="32" y="238" fill="#94a3b8" font-size="14">The service supplies the decision. Busbar controls access, routing, and usage accounting.</text></svg>

## Endpoints

| Dialect | Endpoint | Reported decision units |
|---|---|---|
| `jev` | `POST /v1/systemone` (JSON or `multipart/form-data`) | `usage.units` |
| `nanojev` | `POST /api/evaluate` | `execution.states` |
| `gemini-decisions` | `POST /v1/decisions` (OpenAI's wire, translated to Google's `POST /v1beta/decisions`) | none: `usage.total_input_tokens` and a zero `total_output_tokens` |
| `openai-decisions` | `POST /v1/decisions` (OpenAI's wire, relayed to OpenAI's `POST /v1/decisions`) | none: `usage.input_tokens` and `usage.output_tokens` |

The plane registers `POST /v1/decisions` once. Requests on this route can use a configured `gemini-decisions` or `openai-decisions` model.

In a Jev multipart body, the first part is the JSON document named `request`, followed by separate
named image parts. Start with the first boundary and end at the closing boundary, which may include
trailing spaces or tabs and a final CRLF. Write each part header on a single line. Busbar rejects folded part headers, MIME preambles and epilogues. It applies model splices and request-hook rewrites within the JSON part.

`GET /v1/models` lists the decision models the caller's key may call, in TypeSafe's jev shape: `{"models":[{"name","description","release_date"}]}`. A model's `description` and `release_date` are its `catalog:` entry in the `decisions:` block; a model with no entry is listed with empty strings. The models plane lists on the same path, and Busbar picks the listing by what the key may see: when every name the key may see is a decision model it answers in this shape; when the key also reaches LLM pools or models it answers the models plane's listing (OpenAI `{"object":"list","data":[...]}`, every visible name). A key granted only decision models therefore reads `ModelMetadataList`. The same jev listing is also served at `GET /busbar/decisions/v1/models` whatever else the key may see.

Which endpoint reaches which model's dialect:

| Endpoint | `jev` model | `nanojev` model | `gemini-decisions` model | `openai-decisions` model |
|---|---|---|---|---|
| `POST /v1/systemone` | relayed | translated | translated | translated |
| `POST /api/evaluate` | translated | relayed | translated | translated |
| `POST /busbar/decisions/v1/classify` | translated | translated | translated | translated |
| `POST /v1/decisions` | translated | translated | translated | relayed |

Busbar takes a zero-overhead native relay fast path whenever the caller's wire matches the target
dialect (`jev -> jev`, `nanojev -> nanojev`, `openai-decisions -> openai-decisions`). All other
pairs translate through the plane's canonical decision IR (`ingress -> IR -> target` on requests,
`target -> IR -> ingress` on responses), preserving question types (predicate/noul/boolean, choice,
score), option identifiers, probability distributions, reported confidence, and upstream billing classes.

NanoJev reports no confidence, while the `jev` and `openai-decisions` answers require one. A translated
NanoJev choice or score therefore carries the probability of the chosen option or level as its
`confidence`; the classify route returns `null` for the same upstream. TypeSafe's `usage` requires both
token counts, so a Jev-shaped answer writes a reported count as reported and `0` for a count the upstream
did not report: a `0` there can also mean "not reported". OpenAI-shaped translated answers likewise write
`usage` with `input_tokens_details` and `output_tokens_details`, using `0` for unreported counts or detail
breakdowns, deriving `total_tokens` from `input_tokens + output_tokens` for Jev, and omitting counts that
exceed int32 or contradict the provider's billing rule. Cross-dialect translation accepts at most 128
questions per request across every translated pair. Translated Jev and Gemini
probabilities may sum to one within 0.01, because both are rounded for display.

Busbar passes over locally incompatible requests before contacting the upstream. If the candidates
are exhausted and Busbar prepared no upstream request, a local incompatibility yields HTTP 400
with the last such reason and no charge. If Busbar prepared an upstream request for any
candidate, exhaustion preserves the host's refusal status and message. Both refusals use
the endpoint's own error format.

Fail-closed cross-dialect rules:

- `POST /v1/systemone` (`jev`) to a non-`jev` model: multipart image attachments, JSON `assets`, `box` questions, and 1-option choices or 1-level scores are refused with HTTP 400 before egress.
- `POST /api/evaluate` (`nanojev`) to a non-`nanojev` model: multi-state batches (`states.len() > 1`) are refused with HTTP 400 before egress.
- `POST /v1/decisions` (`openai-decisions`) to a `jev` or `nanojev` model: `input_image`, `audio`, and `videos` inputs are refused with HTTP 400 before egress.
- Any ingress to `gemini-decisions`: requires effective upstream model `gemini-decision-1`; on `/v1/decisions`, non-user roles and remote media are refused before egress.
- Any ingress to `nanojev`: requires a non-empty `state` and non-whitespace instructions and boolean criteria.
- The classify route to a `gemini-decisions` model, for a window with an `assistant` message (Gemini's `input` carries no role): `Gemini Decisions input carries no role: a classify window with an assistant message has no gemini-decisions request`; for a model other than `gemini-decision-1`: `Gemini Decisions requires upstream model gemini-decision-1`.

The table every pair is proven against is `plane-decisions-plugin/tests/vendor_spec/xdialect/cells.tsv`.

### Public Gemini translation

On `POST /v1/decisions`, Busbar projects a plain string or a single user message directly into
Gemini content parts. A request with multiple user messages uses newline-separated JSON records in
the text parts because Gemini concatenates adjacent text parts without a separator. Each text
record contains the one-based `message` number and the original `text` string. An `image` record
contains the `message` number and the one-based `image` number across the request, followed
immediately by the corresponding native image part. An empty content array is represented by a
record with just the `message` number. Empty records alone do not satisfy the input requirement.

An `input_image` part requires `image_url` to be a string with an inline base64 data URL. Top-level
`audio` and `videos` entries may also use objects with `content_type` and `base64`. They follow all
message content, with audio before video. Gemini receives the caller's question instructions verbatim.

## Classifying support tickets

Give the triage application a grant for the classifier it calls. The classify route reads the ticket's messages and candidate labels into the decisions plane's intermediate representation. A provider writer renders the supported request and the plane reads back the label and any reported probabilities. For example, a request containing an assistant message cannot cross to Gemini Decisions because its input has no role field. The plane refuses that mapping before dispatch. A decisions backend returns caller-supplied labels and scores and does not advertise content for an output gate.

## Configure a model

The model name the application uses maps to a provider connection and, optionally, an upstream model name:

```yaml
providers:
  decision-service:
    protocol: jev
    base_url: https://decisions.example.com

decisions:
  models:
    classifier:
      provider: decision-service
      upstream_model: classifier-v1
```

In the complete configuration, the `decision-service` entry also carries the service's
credentials. Every model must name a `provider:` entry. Set connection fields such as
`base_url` and `auth` on that provider. A model's optional `protocol` overrides the provider's protocol.
Without an override, core uses the provider's protocol. Core refuses unknown keys and
unsupported decision dialects.

For Jev and OpenAI, Busbar rewrites the top-level `model` to `upstream_model` when configured. NanoJev uses `model` only for routing. Otherwise, native decision requests preserve the body, except for an explicitly bound request-stage hook rewrite. The public `/v1/decisions` endpoint requires a nonempty `model`. If a legacy decision request omits `model`, core uses only the configured registration default; it does not search the catalog for a compatible model. An absent or inaccessible default is refused by the normal route and scope checks. Decisions currently declares provider-backed catalog members, for which core exposes no registration configuration, so a `models` entry alone cannot serve an unnamed request, even when it is the only compatible model.

Stock NanoJev accepts only the top-level `states` field. In a catalog-only deployment, a native `/api/evaluate` request with only `states` has no default route. Include a `model` alias alongside a nonempty `states` array to select a catalog member. After selection, Busbar removes the alias and sends the original array in a `states` envelope. Extra top-level fields are refused. `/busbar/decisions/v1/classify` can name a configured NanoJev model because it sends only `states` upstream. NanoJev refuses a criteria key that is blank once stripped, so the plane declines a NanoJev member before dispatch when a tier label is whitespace only.

## Controls

| Setting | Purpose |
|---|---|
| `models` | Names callers may target and their provider mappings |
| `hooks` | Named hooks attached to decision requests |
| `catalog` | Description and release date for configured model names |
| `ingress` | Not a setting: decisions traffic is served on the root data listener (`listen`); the plane opens no listener of its own, and an `ingress` block is refused at load |
| `upstream_credentials` | Credential mode for outgoing requests |
| `rate_card`, `fees` | Prices for usage classes and per-request fees |

See [provider connections](https://github.com/GetBusbar/busbar/blob/main/docs/providers.md), [hooks](https://github.com/GetBusbar/busbar/blob/main/docs/hooks.md), and [per-plane rate cards](https://github.com/GetBusbar/busbar/blob/main/docs/configuration.md#per-plane-rate-cards-toolsrate_card-agentsrate_card-streamsrate_card-decisionsrate_card).

## Usage and failures

Jev and NanoJev report `decision` and one `request` fee unit per completed, successful
upstream answer. Jev also reports `input_tokens` and `output_tokens` when supplied. Valid fractional counts retain
micro-unit precision: every count is stated as a total in millionths under its own class (`decision`,
`input_tokens`, `output_tokens`), which a rate card prices per whole unit. TypeSafe's published System One
`Usage` declares only `input_tokens` and `output_tokens`: a Jev success that states both and no decision
count is a far end that declares no decision count. It bills its tokens and the `request` fee, no
decision, and is not marked: the far end's lack of a decision count is its declared capability, not a
degradation. Otherwise a missing or `null` decision count on an upstream success bills no
decision: the answer is marked usage-unread (no floor, no estimate). For NanoJev, which declares its count, that also raises a usage warning.
Malformed or negative counts are excluded from billing.

An upstream answer cut before its end (its connection failed or its deadline passed) bills only the counts
it reported whole before the cut and no `request` fee. A cut success whose billed count was not read whole
is marked usage-unread as truncated (`LEDGER_UNREAD` `LU_TRUNCATED`). For Jev and NanoJev that is
the decision count not read whole, or an `input_tokens` or `output_tokens` member whose name was read
but whose value was not finished at the cut; for `gemini-decisions` and `openai-decisions` it is a billed token count not
read as a whole integer. The counts read whole before the cut still stand. The answer carries one
mark, never two, however many counts the cut hid. A cut failure bills nothing and is not marked.
A caller who disconnects after the upstream has started to answer is settled the same way, once: the
upstream did the work, so the counts read so far bill and a hidden count is marked truncated.

The `gemini-decisions` and `openai-decisions` dialects bill only the `input_tokens` and
`output_tokens` classes as exact non-negative integers. OpenAI includes cached and cache-write
tokens in `usage.input_tokens`. Its `total_tokens` and `*_details` fields contribute no
additional units.

An upstream HTTP non-success ends the attempt without a retry and bills zero usage. On native
Jev, NanoJev and OpenAI relays, the caller receives the upstream status, content type and body. OpenAI also relays `Retry-After` up
to 128 bytes. For Gemini translation on `/v1/decisions`, an upstream non-success that is valid JSON with unique object keys and a string `error.message`,
within 4 MiB and JSON depth 100, keeps its status and reaches the caller as an OpenAI error object: `type`
from the status, Gemini's `error.code` when it is a string (else `null`), its `error.message` unchanged,
and `param` `null`. It also preserves a nonempty `Retry-After` up to 128 bytes. A malformed or
oversized Gemini response yields a local 502. For classification, upstream non-successes and
unusable provider answers yield a bounded 502 `classification_unavailable`.

The returned decision is the service's answer. Busbar does not claim to evaluate its quality or manage versions of the service's decision logic.

## Versioned text classification

`POST /busbar/decisions/v1/classify` provides a bounded, normalized classification response over configured decision models. Requests name a model, a short user/assistant message window, and 2–32 distinct tiers.
Each tier requires a nonempty `label` of at most 128 UTF-8 bytes and a nonempty `description`.
Responses carry a label and only the confidence or probabilities the supported provider contract supplies; missing confidence remains missing. The plane preserves the reported probabilities and accepts a rounding difference in their sum: 1e-6 for OpenAI, NanoJev's own documented 1e-5, and 0.01 for display-rounded `jev` and `gemini-decisions` answers.

Unsupported response shapes, unknown labels, invalid probabilities, and oversized responses fail normalization. Reported upstream usage still bills when normalization fails. Native `/v1/systemone` and `/api/evaluate` calls keep their separate relay behavior.

The classify route reaches a `jev`, `nanojev`, `openai-decisions` or `gemini-decisions` member. For an `openai-decisions` member the plane writes `model` (the member's `upstream_model`, else the caller's), `input` as the ordered `{type: message, role, content}` window, and one `choice` question named `complexity` whose choices are the tiers (the tier label as `value`, its criterion JSON text as `description`). The 2–32 tiers fit OpenAI's range of 2–255 unique choices. The answer must hold exactly one element of type `choice`, whose `choice` is a string equal to one tier label. Non-null `confidence` must be a number from 0 to 1. Non-null `probabilities` must be an array of `{value, probability}` that must name every tier once, sum to one within rounding tolerance and agree with the choice. Absent confidence or probabilities are returned as `null`. The response carries `"schema":"openai-choice-v1"` and `"source":"openai-decisions"`. A refusal answer, a boolean choice, a second answer or any other shape fails normalization with 502 `classification_unavailable`. Usage bills the input and output tokens as OpenAI reports them, with no decision floor and no request fee.

For a `gemini-decisions` member, the effective model is the member's `upstream_model` or,
if unset, the caller's model. It must be `gemini-decision-1`. Gemini's `input` carries no role,
so the plane refuses any window containing an `assistant` message. The plane sends a single
`{type: text, text}` part. A one-message window uses the message text directly. For a
multi-message window, the text part contains a JSON object with the preceding messages in
order in a `context` array and the final message in a `latest_user_request` string. This
preserves message boundaries because Gemini joins adjacent text parts without separators.
The question instructions ask Gemini to classify `latest_user_request` using `context` as
background.

The plane writes one `choice` question under the key `q000` whose `criteria` are the tiers in label order under the keys `c000`, `c001`, ..., each the JSON text `{value, description}` (the tier label as `value`, its criterion JSON text as `description`). The answer must hold exactly the one answer `q000`, of type `choice`, whose `choice` is one criterion key; `confidence` must be a number from 0 to 1 within 0.005 of the winning probability and `probabilities` must name every criterion key once and nothing else, sum to one within rounding tolerance and not contradict the choice (Google requires both of a `choice` answer). The response carries `"schema":"gemini-choice-v1"` and `"source":"gemini-decisions"`. Any other shape fails normalization with 502 `classification_unavailable`. Usage bills the input tokens as Google reports them, with no decision floor and no request fee.

## Adding a dialect

A dialect specifies the `protocol` word, the upstream path, and the usage fields the plane
bills. Adding one changes this plugin only. Core learns the word from the plane's describe
record at boot. Follow the steps used to add `openai-decisions`.

1. Pin the vendor's published document under `plane-decisions-plugin/tests/vendor_spec/`: the verbatim file, its sha256 and its fetch date, with any machine-readable source recorded by commit and sha256. Write the cases from it, each first asserting the pinned line it rests on, and push them red before the fix.
2. In `plane-decisions/src/dialect/mod.rs` (the registry), add the word to `DIALECTS`, its index constant, and its claim in `CLAIMS` (verb and far-end path). Add a route only if callers speak a new wire: `openai-decisions` has none, since callers already speak OpenAI's wire on `POST /v1/decisions`.
3. In the dialect's `mod.rs`, define `USAGE` with the parent member and count paths in metering order (decision or total, input tokens, output tokens). Set the billing rules there and dispatch the constant through `usage` in `plane-decisions/src/dialect/mod.rs`. Declare a billable class only for a new billing unit.
4. In `plane-decisions/src/dialect/mod.rs`, update `reaches` and `classify_reaches`, and wire the dialect's readers and writers into the registry. Add the dialect's column to the endpoint matrix and add its rows to `plane-decisions-plugin/tests/vendor_spec/xdialect/cells.tsv`. The engine's `e2e_xdialect_decisions` suite reads the table and runs each pair on the real binary; no test in this repository reads it. Register the response policy through `dialect::answer`. OpenAI sets `relays_wait` in its `ANSWER` to relay `Retry-After`, and a dialect that buffers and transforms provider responses sets `rendered`.
5. For a new caller wire only: its refusal envelope in its writer, reached through `dialect::refusal_body`.
6. Add the catalog entry (name, `protocol`, `base_url`, `auth`) to the engine's `providers.yaml` and its row to the engine's provider docs, and the dialect's row to the table above.
7. Register the vendor's own test suite if it publishes one; otherwise say that none exists.

What it cost, measured on `openai-decisions`: about 45 lines of product code in those three files, against the 441-line codec and some 20 branch sites of the translating `gemini-decisions`. A relay dialect is a few table rows and a pair rule; a translating one is a codec. Nothing changed in core, the plugin interface or the catalog code. The plane lists its dialect words and emits one shared provider schema (`D_PROVIDER_SCHEMA`, the closed empty object). Core applies that schema to providers reached through models whose resolved dialect is one of those words, in both linked and dropped-in builds.
