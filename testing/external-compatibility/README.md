# Independent Jev API assessment

Run `bash testing/conformance/external-jev.sh` with fresh `CONFORMANCE_OUT`,
`BUSBAR_CHECKOUT`, `BUSBAR_PIN`, `CARGO_TARGET_DIR`, and native `TMPDIR`. This is a
separate external assessment; the engineering suite and admission are unchanged.

The runner executes the full, unmodified
[mandu5/jevcompat suite](https://github.com/mandu5/jevcompat/tree/9f861a856ba4a2ae5e792178f649d356c783bc29)
at `9f861a856ba4a2ae5e792178f649d356c783bc29` (MIT, tool 0.1.1, spec 0.1), plus
its official `typesafe-sdk==0.7.1` case. Exact SDK dependencies are pinned in
`requirements.txt`. The actual inventory is **48 requirements (33 MUST, 15
SHOULD), 24 cases**. SPEC.md maps them to TypeSafe documentation, OpenAPI, and
SDK sources. The specification is independent and unofficial, not endorsed by
TypeSafe.

The assessed endpoint uses real Busbar key authentication: a genuinely new
exclusive Memory instance is initialized through the product's supported
same-open principal startup, and the actual admin API mints the caller key.
The full upstream CLI runs directly against that endpoint, with no filters,
`--no-sdk`, assertion edits, or response-normalizing proxy. The upstream mock
and its deliberate `choice-second` fault provide independent controls.

The authenticated profile owes **32 MUST and all 15 SHOULD requirements**.
`auth.ignored-when-off` is upstream's one inapplicable conditional MUST, not a
waived required check. Other skips, missing results, failed MUSTs, and failed
SHOULDs fail the assessment. The actual auth-off startup refusal is separately
recorded as unsupported-profile evidence: the plane has no RFC 8707 audience,
so core requires its key chain. Product admission is never weakened to boot it.
Its **32 MUST and 13 SHOULD** remain owed and not run; the unsupported profile
does not count as an executed or passing assessment. Decision calls deliberately
require a principal for accounting, independently of the startup audience check.

The shared `GET /v1/models` is served by the LLM plane's model catalogue. A plain
request selects its OpenAI envelope, while Jev expects a different models envelope.
There is currently no Jev negotiation signal on that request. The upstream
`http.models` SHOULD therefore remains an explicit failure; this adapter neither
rewrites the response nor adds a conflicting route. This prevents a claim that
all applicable SHOULD requirements pass, even when every MUST passes.

The provider backend is upstream's declared deterministic fake model. This
assesses the gateway API contract and preservation of upstream semantic
invariants; it does not claim inference quality, calibration, live TypeSafe
service behavior, or nanojev compatibility.

`evaluation.json` records schema, source/host/judge revisions, actual binary and
assembled lock SHA-256, full roster, applicability, owed/pass/fail/skip counts,
all three raw upstream reports and hashes, official SDK package inventory,
control outcomes, and unsupported-profile evidence. Source, virtualenv, staged
build, config, and keys stay in disposable native work directories and are
removed. The exact assembled lock and Cargo metadata are retained as composition
evidence; the resolver must preserve every unrelated dependency pin. Cargo and
SDK setup preserve the runner's short native `TMPDIR`. Full cases run only in
CI. Targeted local accounting checks:

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -I -B testing/external-compatibility/test_jevcompat.py
```
