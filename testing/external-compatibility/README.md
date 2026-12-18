# Independent Jev API assessment (third-party suite, run as provided)

Run `bash testing/conformance/external-jev.sh` with `CONFORMANCE_OUT` set to the evidence
directory, `BUSBAR_CHECKOUT` set to the assembled host checkout, and `BUSBAR_PIN` set to that
checkout's commit SHA. The runner defaults `BUSBAR_BIN` to
`$BUSBAR_CHECKOUT/target/release/busbar`, `BUSBAR_LABEL` to `$BUSBAR_PIN`, and `P` to the
`busbar-release` checkout beside the host checkout. Set those variables to override their
defaults. The launcher is a short shell script; the evidence-directory lock, the report and the registered verdict are written by
`conformance_report jev-run` (Rust). It runs `busbar-conformance` from `PATH` unless
`BUSBAR_CONFORMANCE_BIN` points to the product tool. The suite is staged by
`ci/instruments/jevcompat-stage.sh` in `busbar-release`.

The runner executes the full, unmodified
[mandu5/jevcompat suite](https://github.com/mandu5/jevcompat/tree/9f861a856ba4a2ae5e792178f649d356c783bc29)
at `9f861a856ba4a2ae5e792178f649d356c783bc29` (MIT, tool 0.1.1, spec 0.1), with its
official `typesafe-sdk==0.7.1` case. The SDK's dependencies are pinned by hash in
`requirements.txt`, and the upstream build backend (hatchling and its closure) in `build-requirements.txt`; the
stager installs both with `--require-hashes` and installs the sha256-verified archive itself, not a second fetch. The inventory is **48 requirements (33 MUST, 15 SHOULD), 24 cases**;
`roster.json` is the frozen list. SPEC.md in the suite maps them to TypeSafe
documentation, OpenAPI and SDK sources. The specification is independent and unofficial,
not endorsed by TypeSafe.

Three legs, each the suite's own command (`jevcompat test <url> --model jev-latest
--key-env ... --json ...`), with no case filter, no `--no-sdk`, no assertion edit and no
response-normalizing proxy:

1. Control: the suite against its own reference server (`jevcompat mock`). It must pass.
2. Negative control: the suite against its reference server with the deliberate
   `choice-second` fault. It must be graded red.
3. Subject: the suite against an actual busbar, booted with real key authentication, the
   caller key minted through the admin API, the provider being the suite's reference
   server.

The product tool writes `busbar.conformance.verdict/2` to
`$CONFORMANCE_OUT/decisions-jev/verdict.json`, with counts and every case ID. The same
directory holds the raw reports and logs. The suite has two conditional requirements, `auth.bearer` and `auth.ignored-when-off`
(upstream runner.py `conditional`, re-read from the staged source at run time); the one that does not apply to
the subject's authentication mode is listed as not applicable, and every other skip counts as a skip.

Two results are published and labelled apart. The third-party result is the kit's own `summary.verdict`
(conformant, not conformant, incomplete or not tested) with its `summary.MUST` and `summary.SHOULD` counts,
verbatim; a failed SHOULD leaves its verdict "conformant". Separately, the assertion OURS
`jev.every-owed-requirement-passes` is our stricter rule: every owed requirement, MUST and SHOULD, passes. A
failed SHOULD fails that assertion and the job; it never rewrites the kit's verdict.

The conformance judge for the registered suite `jev` reads `busbar.conformance.verdict/1` from
`$CONFORMANCE_OUT/verdict.json`. The launcher reports `pass` when the product tool
exits successfully, its verdict reports `pass`, `report.json` is written from a fresh `subject.json`, and OURS holds.
OURS holds only when the subject's results name every `roster.json` requirement (profile exclusions aside) and the raw per-level counts agree with the kit summary, including conditional skips. Product `partial` and `failed`
become `fail` with the product's reason. Product `not-run` remains `not-run` with its
reason and `armed: false`. Missing or invalid product verdicts produce `fail`.
Direct reruns validate the host inputs before clearing the previous verdicts under an
output-directory lock. The launcher refuses symbolic links at the output directory and
its `decisions-jev` subdirectory.

The verdict mapping is covered by `plane-decisions-plugin/tests/third_party_reports.rs`.

`GET /v1/models` is shared with the LLM plane. Core arbitrates a shared listing path by what the key may see
(crates/busbar listener_native_unbilled.rs `listing`): a key granted only decision models reads this plane's jev
listing. The subject's caller key is granted `allowed_decisions` only and the subject runs no LLM pool, so `http.models`
is expected to pass. The runner neither rewrites the response nor adds a conflicting route.

The provider behind busbar is the suite's deterministic reference model. This assesses
the gateway's API contract; it does not claim inference quality, live TypeSafe service
behaviour or nanojev compatibility.

Our earlier adapter around this suite (385 lines, not Rust) is not restored: the legs
above are driven by the Rust tool.
