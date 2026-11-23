# Independent Jev API assessment (third-party suite, run as provided)

Run `bash testing/conformance/external-jev.sh` with `CONFORMANCE_OUT` set to the evidence
directory, `BUSBAR_CHECKOUT` set to the assembled host checkout, and `BUSBAR_PIN` set to that
checkout's commit SHA. The runner defaults `BUSBAR_BIN` to
`$BUSBAR_CHECKOUT/target/release/busbar`, `BUSBAR_LABEL` to `$BUSBAR_PIN`, and `P` to the
`busbar-release` checkout beside the host checkout. Set those variables to override their
defaults. The launcher uses `python3` and runs `busbar-conformance` from `PATH` unless
`BUSBAR_CONFORMANCE_BIN` points to the product tool. The suite is staged by
`ci/instruments/jevcompat-stage.sh` in `busbar-release`.

The runner executes the full, unmodified
[mandu5/jevcompat suite](https://github.com/mandu5/jevcompat/tree/9f861a856ba4a2ae5e792178f649d356c783bc29)
at `9f861a856ba4a2ae5e792178f649d356c783bc29` (MIT, tool 0.1.1, spec 0.1), with its
official `typesafe-sdk==0.7.1` case. The SDK's dependencies are pinned in
`requirements.txt`. The inventory is **48 requirements (33 MUST, 15 SHOULD), 24 cases**;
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
directory holds the raw reports and logs. `auth.ignored-when-off` is the suite's one
conditional requirement that does not apply when authentication is on; it is listed as
not applicable, and every other skip counts as a skip. A failed SHOULD is a failed case:
the page shows green only when every owed requirement passes.

The conformance judge for the registered suite `jev` reads `busbar.conformance.verdict/1` from
`$CONFORMANCE_OUT/verdict.json`. The launcher reports `pass` when the product tool
exits successfully and its verdict reports `pass`. Product `partial` and `failed`
become `fail` with the product's reason. Product `not-run` remains `not-run` with its
reason and `armed: false`. Missing or invalid product verdicts produce `fail`.
Direct reruns validate the host inputs before clearing the previous verdicts under an
output-directory lock. The launcher refuses symbolic links at the output directory and
its `decisions-jev` subdirectory.

Run `bash testing/conformance/external-jev-selftest.sh` on a conformance runner to
exercise the verdict mapping with a stub product tool.

Known at the time of restoring: the shared `GET /v1/models` is served by the LLM plane's
model catalogue in its OpenAI envelope, while Jev expects its own envelope. The suite's
`http.models` SHOULD therefore fails until the route can tell the two apart. The runner
neither rewrites the response nor adds a conflicting route.

The provider behind busbar is the suite's deterministic reference model. This assesses
the gateway's API contract; it does not claim inference quality, live TypeSafe service
behaviour or nanojev compatibility.

Our earlier adapter around this suite (385 lines, not Rust) is not restored: the legs
above are driven by the Rust tool.
