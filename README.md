<!-- fleet:header:begin (rendered by `busbar-release plugin heal` from example-private/busbar-release template/ and busbar's plugins.yaml; edit it there) -->
# busbar-plane-decisions

First-party signed kind:plane plugin cdylib: the decisions plane, packaged as a droppable busbar plugin. Drop the signed tarball into plugins/.

| kind | alias | crate | busbar | license |
|---|---|---|---|---|
| `plane` | `decisions` | `busbar-plane-decisions-plugin` | 1.6.0 (pinned in `.busbar-ref`) | Apache-2.0 |

<!-- fleet:header:end -->

## What it is for

`busbar-plane-decisions` is busbar's decisions plane: a decision request routed by its `model` to a
decision provider, governed and metered as busbar meters a request. Its two original dialects
relay native requests.

- `jev` accepts JSON or `multipart/form-data` at `POST /v1/systemone`. The first form part,
  named `request`, holds the JSON document. Each image travels in its own named part.
- `nanojev` accepts JSON at `POST /api/evaluate`.

Busbar rewrites the JSON document's top-level `model` to the route's `upstream_model` when
configured. A bound request-stage hook can replace the JSON document. In a multipart
request these edits apply to the `request` part, and the image parts pass through unchanged.

The opt-in `gemini-decisions` profile translates `POST /v1/decisions` to Google's native Decisions
API. Its supported subset and distinct accounting are described below; it is not a generic Gemini
text-generation profile.

The legacy dialects bill in the classes `decision`, `request`, `input_tokens` and
`output_tokens`. Jev reads `usage.units` and the usage's tokens. NanoJev reads
`execution.states`. Each completed, successful upstream answer counts one `request` fee unit.
Reported counts are exact non-negative decimals. A fractional count such as `2.5` bills in exact
micro-units. A successful answer without a decision count is relayed unchanged and bills no decision: it is
marked usage-unread (no floor, no estimate). A Jev success that states both `input_tokens` and
`output_tokens` and no `usage.units` is the exception: its far end declares no decision count, so it
bills its tokens and the `request` fee and is not marked. The same holds for classification over these dialects.
A missing NanoJev count or a non-object success body also raises a usage warning.

## Config

Off unless the deployment writes a `decisions:` section. The plane has no settings of its own: the `decisions:`
section's members (`models`, `hooks`, `upstream_credentials`, `catalog`, `rate_card` and `fees`) are
core's, read and validated by core, which picks the provider for the model the plane states, prices the
plane's classes and relays the credential.

Every model must name a `provider:` entry. Set connection fields such as `base_url` and `auth` on
that provider. A model's optional `protocol` overrides the provider's protocol.
Without an override, core uses the provider's protocol. The resolved dialect must be `jev`,
`nanojev`, `gemini-decisions` or `openai-decisions`.

Decisions traffic is served on the root data listener (`listen`); the plane opens no listener of its own, so a `decisions.ingress` block is refused at load. The plane opens on any older
bag that is one JSON object and writes nothing back: it holds no data, so there is nothing to convert.

## Diagnostics

The plane declares no error number of its own. A success whose usage count cannot be read is logged by the
plane (benign-recurring: each instance warns once per dialect and member, and logs later occurrences at
debug). Jev and NanoJev treat a `null` count as absent. A missing decision count on a successful
upstream answer bills no decision: the answer is marked usage-unread (no floor, no estimate). A present unreadable legacy count, such as a string,
a negative number, a number finer than a micro-unit, or one spelled in more than 31 bytes, produces
an audit row `usage.count_refused`. Unreadable counts are excluded from billing, and nothing
substitutes for an absent decision count. Gemini missing usage remains unknown and raises a
measurement diagnostic. Valid sibling token counts still settle.

## Gemini Decision 1 inline compatibility

Point the model's `provider:` at a provider with the origin
`https://generativelanguage.googleapis.com`. Set `protocol: gemini-decisions` on the provider or
as the model's override, and set `upstream_model: gemini-decision-1` on the model. Core owns
selection, origin policy, credentials,
admission, quota and pricing. The plugin declares Google's upstream route,
`POST /v1beta/decisions`. It never reads a key or makes its own HTTP calls. The key travels as the
provider's `auth` binding states (for Google, `style: api-key` with `header: x-goog-api-key`). A caller cannot override
the origin or credential in the request.

```json
{"model":"your-configured-alias","input":"The parcel arrived broken.","questions":[{"name":"damaged","type":"predicate","instructions":"Does the customer report damage?"}]}
```

Before selecting a provider for `POST /v1/decisions`, Busbar requires valid JSON within
32 MiB and a maximum nesting depth of 100, with unique keys in every object and a nonempty
top-level `model` string. These checks apply to both Gemini translation and the native OpenAI relay.
The legacy `jev` and `nanojev` ingresses state no byte bound: their JSON document is read to a nesting depth
of 128, and a body nested deeper is refused as one that does not parse.

For an `openai-decisions` member (provider origin `https://api.openai.com`), Busbar relays the
request to OpenAI's own `POST /v1/decisions`. The relay preserves the request body apart from
the configured `model` splice and any bound request-stage hook rewrite. The response retains
its body, status and `Retry-After` header (up to 128 bytes). It bills only `usage.input_tokens`
and `usage.output_tokens` as exact non-negative integers.

For Gemini translation, the public question array accepts predicates, choices with distinct
boolean/string values, and scores with labelled levels. The response array preserves question
order, repeated or omitted names, typed choice values and score labels. Busbar validates native
`noul`, choice and score results before sending a success body. Choice and score answers
include the provider's confidence values.

Input can be text or ordered user messages containing text and inline image parts. Top-level
`audio` and `videos` accept base64 data URLs or `{content_type,base64}` objects and follow input
parts in that order. Limits are 128 questions, 2–255 choices, 2–10 score levels, 16 images,
four audio clips, two videos, 20 MiB aggregate decoded inline media, a 32 MiB encoded upstream
request and a 4 MiB upstream/normalized response. Google enforces actual media validity,
dimensions, duration and context tokens. Configured host bounds may be smaller.

Busbar accepts the following MIME types for inline media.

| Media | Accepted MIME types |
|---|---|
| Image | `image/png`, `image/jpeg`, `image/webp`, `image/heic`, `image/heif`, `image/gif`, `image/bmp`, `image/tiff` |
| Audio | `audio/wav`, `audio/mp3`, `audio/mpeg`, `audio/aiff`, `audio/aac`, `audio/ogg`, `audio/flac`, `audio/m4a`, `audio/opus`, `audio/webm`, `audio/l16`, `audio/alaw`, `audio/mulaw` |
| Video | `video/mp4`, `video/mpeg`, `video/mpg`, `video/mov`, `video/avi`, `video/webm`, `video/wmv`, `video/x-flv`, `video/3gpp` |

Remote media, PDFs, box questions, non-user roles, tool/history blocks, streaming, caching and
generation options are explicitly unsupported in Gemini translation. The translator rejects
unsupported fields before egress. When the plane renders a local `/v1/decisions` error,
the body contains an `error` object with `type`, `code`, `message` and `param`. The host handles
`401` authentication refusals. Gemini non-successes preserve the upstream status when the body is valid JSON within the size
and depth limits, its object keys are unique, and `error.message` is a string; the body reaches the
caller as that OpenAI `error` object, with Gemini's string `error.code` (else `null`) and its
`error.message` unchanged. A preserved response also carries a nonempty
`Retry-After` up to 128 bytes. Preserved 401 and 405 responses also relay any
`WWW-Authenticate` or `Allow` fields, respectively, that the provider connection delivers. Malformed or oversized Gemini responses become bounded 502 errors while known usage
from an upstream success still settles.

This incremental slice refuses `/v1/systemone` → Gemini before egress. That translation remains
planned: legacy System One declares a Jev admission minimum before target selection, so enabling
Gemini there first needs the shared selected-profile estimate contract. The keyed codec and its
fixtures do not advertise a working route pair. Existing Jev/NanoJev ingress behavior is preserved.
The remaining admission prerequisite is tracked in [Decisions #6](https://github.com/GetBusbar/busbar-plane-decisions/-/work_items/6).

Only exact integer `usage.total_input_tokens` and zero `total_output_tokens` are measured;
`total_tokens` must agree. Modality metadata is validated without billing tokens a second time.
No Jev decision/request fee or token estimate is fabricated. Operator rate cards and admission
reservations remain host configuration. Google's documented paid price on 16 November 2026 is
USD 0.10 per million input tokens, with zero output tokens; this dated fact does not select an
account tier or install a price.

Primary contracts: [Google Decisions](https://aistudio.google.com/docs/decisions-api),
[Google pricing](https://aistudio.google.com/docs/pricing#gemini-decision).
Tests use synthetic provider fixtures, not live credentials. Remote-image fetching, other major
provider adapters, release-bound capability publication and assembled host admission/custody
qualification remain separate work; an existing Jev-shaped endpoint is not provider certification.

## Build

```bash
cargo build --release --locked -p busbar-plane-decisions-plugin --lib --features dropped-in
```

## Tests

Set `BUSBAR_PLUGIN_CDYLIB` to the absolute path of the dropped-in library from the build
above. The following Linux example uses Cargo's default target directory.

```bash
BUSBAR_PLUGIN_CDYLIB="$PWD/target/release/libbusbar_plane_decisions_plugin.so" cargo test --release --workspace --locked
```

## License

Apache-2.0. See [LICENSE](LICENSE).

## Versioned text classification

`POST /busbar/decisions/v1/classify` is a decisions-plugin operation (`classify_v1`), served whenever a decision model is configured. Normal authentication, model authorization, budgets and usage metering apply. It accepts a maximum 64 KiB document:

```json
{"version":1,"model":"classifier","messages":[{"role":"user","text":"Summarize this sentence"}],"tiers":[{"label":"easy","description":"Simple requests","examples":[]},{"label":"hard","description":"Requests requiring several reasoning steps","examples":[]}]}
```

The window must end in a nonempty user message, contain only user and assistant roles, and
contain at most 33 messages. Each request names 2–32 distinct tiers. Each tier requires a
nonempty `label` of at most 128 UTF-8 bytes and a nonempty `description`.

| Target dialect | Provider request | Provider answer | Result schema |
|---|---|---|---|
| `jev` | Window as `state` and a Choice at `questions.complexity` | Choice at `answers.complexity` | `jev-choice-v1` |
| `nanojev` | One `states` item named `complexity`, with the window as JSON text and a Choice at `questions.complexity` | One `complexity` state whose `answers.complexity` is a Choice | `nanojev-choice-v1` |
| `openai-decisions` | Window as ordered input messages and one `complexity` choice question with tier labels as values | One choice answer naming a tier label | `openai-choice-v1` |
| `gemini-decisions` | User-only window in one text part and one choice question at `q000` with keyed criteria | Choice at `answers.q000` naming a criterion key, with confidence and probabilities | `gemini-choice-v1` |

Gemini requires the effective upstream model `gemini-decision-1` and refuses a window with
any assistant message before egress. For one user message, the text part contains the
message itself. For multiple user messages, it contains a JSON object with earlier messages
in the ordered `context` array and the final message in `latest_user_request`. The NanoJev
request contains only the `states` envelope.
The plane buffers at most 64 KiB of provider response and returns `version`, `label`,
`confidence`, `probabilities`, `source` and `schema`. Probability keys in the result are tier
labels. Missing confidence and probabilities are represented as `null`. Jev and OpenAI report
confidence when provided, and NanoJev always yields `null` confidence. Consumers should default
to abstention on missing confidence.

Upstream non-successes, unknown labels, invalid probabilities, unsupported response shapes and
overflow produce a bounded 502 `classification_unavailable`. Readable usage from successful
upstream responses still bills when normalization fails. See the detailed mappings in the
[Decisions guide](docs/decisions.md#versioned-text-classification).

Provider contracts: [TypeSafe System One API](https://docs.typesafe.ai/api/system-one), [NanoJev inference input and output implementation](https://github.com/TianyuCodings/NanoJev/blob/main/scripts/predict_toy_decisions.py). Fixtures follow the Choice schemas inspected on 10 November 2026; unsupported provider variants fail normalization.

The assembled LLM, complexity-hook and Decisions confidence-routing composition (formerly the root cell `assembled_confidence_routing_preserves_custody_usage_and_fallback`) loads other plugins, so it lives in the QA integration suite (GetBusbar/busbar #217), not in this repository. Synthetic upstream answers cover normalization, absent grants, incomplete modality projection, independent child usage and authorized provider fallback; they make no classifier-quality claim.
