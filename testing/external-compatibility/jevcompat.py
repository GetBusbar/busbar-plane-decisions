#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Execute the complete independent Jev suite against actual authenticated Busbar."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import secrets
import signal
import subprocess
import sys
import threading
import shutil
import tomllib

sys.dont_write_bytecode = True
UPSTREAM = "https://github.com/mandu5/jevcompat.git"
REVISION = "9f861a856ba4a2ae5e792178f649d356c783bc29"
SDK_VERSION = "0.7.1"
NOT_APPLICABLE = {"auth.bearer", "auth.missing", "auth.invalid"}
PROFILES = {"auth-off": NOT_APPLICABLE, "auth-on": {"auth.ignored-when-off"}}
ENTRY = "import sys;sys.path.insert(0,sys.argv.pop(1));from jevcompat.cli import main;raise SystemExit(main())"


def digest(path):
    h = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def command(argv, log, timeout=300, env=None):
    """Bound and reap our subprocess group; keep its output at the specified destination."""
    with Path(log).open("w") as output:
        proc = subprocess.Popen(argv, stdout=output, stderr=subprocess.STDOUT,
                                env=env, start_new_session=True)
        try:
            return proc.wait(timeout)
        except BaseException as error:
            os.killpg(proc.pid, signal.SIGTERM)
            try:
                proc.wait(5)
            except subprocess.TimeoutExpired:
                os.killpg(proc.pid, signal.SIGKILL)
                proc.wait(5)
            if isinstance(error, subprocess.TimeoutExpired):
                return 124
            raise


def account(report, inventory, profile="auth-off"):
    """Count every upstream judgment; never reinterpret a request or response."""
    rows = report.get("results", [])
    ids = [row["id"] for row in rows]
    if len(ids) != len(set(ids)) or set(ids) != set(inventory):
        raise ValueError("upstream result inventory is missing, duplicated, or unexpected")
    if any(row["status"] not in ("pass", "fail", "skip") for row in rows):
        raise ValueError("unknown upstream requirement status")
    not_applicable = PROFILES[profile]
    levels = {}
    for level in ("MUST", "SHOULD"):
        declared = [row for row in rows if inventory[row["id"]]["level"] == level]
        owed = [row for row in declared if row["id"] not in not_applicable]
        levels[level] = {"declared": len(declared), "owed": len(owed),
                         **{state: sum(row["status"] == state for row in owed)
                            for state in ("pass", "fail", "skip")}}
    failed = [row["id"] for row in rows if row["status"] == "fail"]
    missing = [row["id"] for row in rows if row["status"] == "skip" and row["id"] not in not_applicable]
    conditional = [{"id": row["id"], "reason": row.get("reason", "")}
                   for row in rows if row["status"] == "skip" and row["id"] in not_applicable]
    complete = (report.get("summary", {}).get("conformant") is True
                and not (failed or missing or report.get("aborted") or report.get("case_errors")
                         or report.get("inconclusive")))
    return {"levels": levels, "failed": failed, "missing": missing,
            "conditional_not_applicable": conditional, "complete": complete,
            "upstream_summary": report.get("summary")}


def not_run(inventory, profile):
    excluded = PROFILES[profile]
    levels = {}
    for level in ("MUST", "SHOULD"):
        declared = [key for key, row in inventory.items() if row["level"] == level]
        owed = set(declared) - excluded
        levels[level] = {"declared": len(declared), "owed": len(owed), "pass": 0, "fail": 0, "skip": len(owed)}
    return {"status": "not-run", "levels": levels, "failed": [], "missing": sorted(set(inventory) - excluded),
            "conditional_not_applicable": [{"id": key, "reason": "upstream auth-off conditional"} for key in sorted(excluded)],
            "complete": False, "upstream_summary": None}


def failed_tool(message, log):
    return RuntimeError(message + ": " + Path(log).read_text(errors="replace")[-4000:])


def load_module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def prepare(args):
    source = args.work / "upstream"
    subprocess.run(["git", "init", "-q", str(source)], check=True, timeout=15)
    if command(["git", "-C", str(source), "fetch", "--depth", "1", UPSTREAM, REVISION],
               args.work / "source-fetch.log") != 0:
        raise failed_tool("cannot fetch the exact pinned independent suite", args.work / "source-fetch.log")
    subprocess.run(["git", "-C", str(source), "checkout", "--detach", REVISION],
                   check=True, capture_output=True, timeout=15)
    head = subprocess.check_output(["git", "-C", str(source), "rev-parse", "HEAD"], text=True).strip()
    dirty = subprocess.check_output(["git", "-C", str(source), "status", "--porcelain"], text=True)
    if head != REVISION or dirty:
        raise RuntimeError("the independent test source is not the exact clean pinned revision")
    python = args.work / "venv" / "bin" / "python"
    subprocess.run([sys.executable, "-m", "venv", str(args.work / "venv")], check=True, timeout=90)
    requirements = Path(__file__).with_name("requirements.txt")
    env = dict(os.environ, PIP_CACHE_DIR=str(args.work / "pip-cache"), PYTHONDONTWRITEBYTECODE="1")
    if command([str(python), "-m", "pip", "install", "--disable-pip-version-check",
                "-r", str(requirements)], args.work / "sdk-install.log", env=env) != 0:
        raise failed_tool("the pinned official TypeSafe SDK could not be installed", args.work / "sdk-install.log")
    command([str(python), "-m", "pip", "freeze", "--all"], args.out / "python-packages.txt")
    return source, python


def verify_composition(before, after):
    def others(lock):
        return [package for package in lock["package"] if package["name"] != "busbar-plane-decisions"]
    if others(before) != others(after):
        raise ValueError("external subject composition changed unrelated dependency pins")
    plane = [package for package in after["package"] if package["name"] == "busbar-plane-decisions"]
    if len(plane) != 1 or "source" in plane[0]:
        raise ValueError("external subject does not resolve exactly the candidate plane")


def build_subject(args):
    plugin = Path(__file__).resolve().parents[2]
    compose = plugin / "testing" / "jev-conformance" / "compose.sh"
    manifest = args.work / "host" / "dist" / "default" / "Cargo.toml"
    if command(["bash", str(compose), str(args.checkout), str(plugin / "plane-decisions"),
                str(args.work / "host")], args.work / "compose.log") != 0:
        raise failed_tool("the actual product composition could not be staged", args.work / "compose.log")
    import re
    match = re.search(r'^busbar-plane-decisions\s*=\s*\{[^}\n]*\bgit\s*=\s*"([^"]+)"',
                      manifest.read_text(), re.M)
    if not match:
        raise RuntimeError("the product distribution names no decisions plane source")
    patch = f'patch."{match[1]}".busbar-plane-decisions.path="{plugin / "plane-decisions"}"'
    lock = manifest.with_name("Cargo.lock")
    before = tomllib.loads(lock.read_text())
    original_lock_hash = digest(lock)
    env = dict(os.environ, CARGO_PROFILE_DEV_DEBUG="0")
    if command(["cargo", "update", "--manifest-path", str(manifest), "-p", "busbar-plane-decisions",
                "--config", patch], args.work / "compose-update.log", env=env) != 0:
        raise failed_tool("the staged candidate path could not be resolved", args.work / "compose-update.log")
    verify_composition(before, tomllib.loads(lock.read_text()))
    metadata = subprocess.check_output(["cargo", "metadata", "--locked", "--format-version", "1",
        "--manifest-path", str(manifest), "--config", patch], env=env, stderr=subprocess.PIPE, text=True, timeout=300)
    planes = [package for package in json.loads(metadata)["packages"] if package["name"] == "busbar-plane-decisions"]
    if len(planes) != 1 or Path(planes[0]["manifest_path"]).resolve() != plugin / "plane-decisions" / "Cargo.toml":
        raise RuntimeError("the composition metadata does not name this exact candidate plane")
    (args.out / "composition-metadata.json").write_text(metadata)
    shutil.copyfile(lock, args.out / "assembled.Cargo.lock")
    if command(["cargo", "build", "--locked", "--manifest-path", str(manifest), "--bin", "busbar",
                "--target-dir", str(args.target), "--config", patch],
               args.work / "build.log", timeout=1800, env=env) != 0:
        raise failed_tool("the actual assembled Busbar binary failed to build", args.work / "build.log")
    tree = subprocess.check_output(["cargo", "tree", "--manifest-path", str(manifest),
                                    "-i", "busbar-plane-decisions", "--config", patch],
                                   text=True, stderr=subprocess.PIPE, timeout=120)
    if f'({plugin / "plane-decisions"})' not in tree.splitlines()[0]:
        raise RuntimeError("the binary did not link this checkout's decisions plane")
    return args.target / "debug" / "busbar", {"input_lock_sha256": original_lock_hash,
        "lock_file": "assembled.Cargo.lock", "lock_sha256": digest(lock),
        "metadata_file": "composition-metadata.json", "metadata_sha256": digest(args.out / "composition-metadata.json")}


def suite(python, source, url, name, out, key=None):
    raw = out / (name + ".json")
    raw.unlink(missing_ok=True)
    argv = [str(python), "-I", "-B", "-c", ENTRY, str(source / "src"), "test", url,
            "--model", "jev-latest", "--json", str(raw)]
    env = dict(os.environ, PYTHONDONTWRITEBYTECODE="1")
    if key:
        argv += ["--key-env", "JEVCOMPAT_CALLER_KEY"]
        env["JEVCOMPAT_CALLER_KEY"] = key
    # Full upstream CLI: no case filter, --no-sdk, assertion patch, or normalizing proxy.
    rc = command(argv, out / (name + ".log"), timeout=1200, env=env)
    return {"exit": rc, "argv": argv, "raw": raw.name,
            "sha256": digest(raw) if raw.exists() else None}, json.loads(raw.read_text()) if raw.exists() else None


def stop_product(proc, log):
    if proc is not None:
        if proc.poll() is None:
            os.killpg(proc.pid, signal.SIGTERM)
        try:
            proc.wait(15)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.wait(5)
    if log is not None:
        log.close()


def boot(args, binary, fixture, backend, provider_key, profile):
    work = args.work / profile
    work.mkdir(exist_ok=False)  # This provisioner creates an exclusive, genuinely new instance.
    data, admin = fixture.free_ports(2)
    providers_file = work / "providers.yaml"
    providers_file.write_text(json.dumps({"typesafe": {"protocol": "jev", "base_url": backend, "error_map": {}}}))
    cfg = {"listen": f"127.0.0.1:{data}", "admin_listen": f"127.0.0.1:{admin}",
           "store": {"module": "memory"}, "providers": {"typesafe": {}}, "models": {},
           "providers_file": str(providers_file), "auth": {"chain": [], "admin_auth": []},
           "advanced": {"allow_destinations": ["127.0.0.1"]},
           "decisions": {"models": {"jev-latest": {"provider": "typesafe"}},
                         "rate_card": {"jev-latest": {"units": {"decision": 1, "input_tokens": 0, "output_tokens": 0}}}}}
    (work / "provider-token").write_text(provider_key or secrets.token_hex(24))
    cfg["providers"]["typesafe"]["api_key"] = {"file": str(work / "provider-token")}
    operator = None
    if profile == "auth-on":
        operator = secrets.token_hex(24)
        (work / "operator-token").write_text(operator)
        generated = subprocess.run([str(binary), "--generate-signing-key"], capture_output=True, check=True, timeout=30)
        (work / "signing.key").write_bytes(generated.stdout)
        cfg["identity-providers"] = {"admin-tokens": {"module": "admin-tokens", "token": {"file": str(work / "operator-token")}}}
        cfg["auth"] = {"chain": ["keys"], "admin_auth": ["admin-tokens"], "signing_key": {"file": str(work / "signing.key")}}
    config = work / "config.yaml"
    config.write_text(json.dumps(cfg, indent=2) + "\n")
    argv = [str(binary)]
    receipt = {"config_sha256": digest(config), "providers_sha256": digest(providers_file)}
    if profile == "auth-on":
        creation = work / "created.json"
        creation.write_text(json.dumps({"newly_created_namespace": True, "sender_quiesced": True,
            "backend_quiesced": True, "ephemeral_instance": True, "exclusive_instance": True,
            "actor": "external-jev-fixture", "reason": "new exclusive Memory instance before any serving"}))
        helper = args.checkout / "testing" / "evidence-conformance" / "fresh_start.py"
        argv = load_module("jev_fresh_start", helper).prepare(binary, config, providers_file,
                                                             work / "principal-startup", creation)
        receipt["creation_sha256"] = digest(creation)
        receipt["principal_binding_sha256"] = digest(work / "principal-startup" / "bindings.json")
    log = (work / "busbar.log").open("wb")
    proc = None
    try:
        env = dict(os.environ, BUSBAR_CONFIG=str(config), BUSBAR_PROVIDERS=str(providers_file))
        proc = subprocess.Popen(argv, cwd=work, env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        fixture.wait_healthy(data, proc, 60, str(work / "busbar.log"))
        key = None
        if profile == "auth-on":
            fixture.wait_listening(admin, proc, 30, str(work / "busbar.log"))
            status, body = fixture.http_call(admin, "POST", "/api/v1/admin/keys",
                json.dumps({"name": "external-jev"}).encode(),
                {"authorization": "Bearer " + operator, "content-type": "application/json"})
            minted = json.loads(body)
            if status not in (200, 201) or not minted.get("token") or not minted.get("id"):
                raise RuntimeError(f"actual admin key mint failed: HTTP {status}")
            key = minted["token"]
            receipt["minted_key_id"] = minted["id"]
        return proc, log, f"http://127.0.0.1:{data}", key, receipt
    except Exception:
        stop_product(proc, log)
        raise


def exercise(args, source, python, binary, result):
    plugin = Path(__file__).resolve().parents[2]
    fixture = load_module("jev_boot_fixture", plugin / "testing" / "jev-conformance" / "judge.py")
    sys.path.insert(0, str(source / "src"))
    from jevcompat import spec as external_spec
    from jevcompat.checks import CASES
    from jevcompat.mock import MockConfig, make_server
    inventory = {r.id: {"level": r.level, "section": r.section, "title": r.title} for r in external_spec.REQUIREMENTS.values()}
    if inventory != result["roster"]["requirements"] or [case.name for case in CASES] != result["roster"]["cases"]:
        raise RuntimeError("the pinned upstream source and frozen complete roster differ")
    result["judge"].update(license_sha256=digest(source / "LICENSE"), spec_sha256=digest(source / "SPEC.md"))
    result["host"]["binary_sha256"] = digest(binary)
    for profile in ("auth-on",):
        servers, threads = [], []
        try:
            provider_key = secrets.token_hex(24) if profile == "auth-on" else None
            backend = None
            for kind, faults in (("control", ()), ("negative", ("choice-second",))):
                server = make_server(MockConfig(key=provider_key, faults=frozenset(faults)))
                thread = threading.Thread(target=server.serve_forever, daemon=True)
                servers.append(server); threads.append(thread); thread.start()
                url = "http://127.0.0.1:" + str(server.server_address[1])
                name = profile + "-" + kind
                receipt, raw = suite(python, source, url, name, args.out, provider_key)
                receipt["accounting"] = account(raw, inventory, profile) if raw else None
                if kind == "control":
                    backend = url
                    receipt["ok"] = raw is not None and receipt["exit"] == 0 and receipt["accounting"]["complete"]
                else:
                    receipt["ok"] = receipt["exit"] == 1 and raw is not None and any(
                        row["id"] == "choice.argmax" and row["status"] == "fail" for row in raw["results"])
                result["legs"][name] = receipt
            proc, log = None, None
            try:
                proc, log, url, key, fixture_receipt = boot(args, binary, fixture, backend, provider_key, profile)
                receipt, raw = suite(python, source, url, profile + "-subject", args.out, key)
                receipt["fixture"] = fixture_receipt
                receipt["accounting"] = account(raw, inventory, profile) if raw else None
                receipt["ok"] = raw is not None and receipt["exit"] == 0 and receipt["accounting"]["complete"]
                result["legs"][profile + "-subject"] = receipt
            except Exception as error:
                result["legs"][profile + "-subject"] = {"ok": False, "status": "not-run", "reason": str(error)}
            finally:
                stop_product(proc, log)
        finally:
            for server, thread in zip(servers, threads):
                server.shutdown(); server.server_close(); thread.join(5)
    # Retain the actual unsupported startup refusal without weakening product admission.
    with_server = make_server(MockConfig())
    thread = threading.Thread(target=with_server.serve_forever, daemon=True)
    thread.start()
    proc, log = None, None
    try:
        backend = "http://127.0.0.1:" + str(with_server.server_address[1])
        proc, log, _, _, _ = boot(args, binary, fixture, backend, None, "auth-off")
        result["unsupported_profiles"]["auth-off"] = {"status": "not-claimed", "reason": "startup succeeded; only the supported authenticated profile is assessed",
            "accounting": not_run(inventory, "auth-off")}
    except Exception as error:
        reason = str(error)
        status = "unsupported" if "bound no admission" in reason else "not-run"
        result["unsupported_profiles"]["auth-off"] = {"status": status, "reason": reason,
            "accounting": not_run(inventory, "auth-off")}
    finally:
        stop_product(proc, log)
        with_server.shutdown(); with_server.server_close(); thread.join(5)
    return len(result["legs"]) == 3 and all(leg["ok"] for leg in result["legs"].values())


def evaluation(args):
    plugin = Path(__file__).resolve().parents[2]
    roster = json.loads(Path(__file__).with_name("roster.json").read_text())
    result = {"schema": "busbar.external-conformance.evaluation/1", "suite": "jev", "status": "fail",
              "source": {"repository": "GetBusbar/busbar-plane-decisions", "commit": subprocess.check_output(["git", "-C", str(plugin), "rev-parse", "HEAD"], text=True).strip()},
              "host": {"repository": "GetBusbar/busbar", "commit": subprocess.check_output(["git", "-C", str(args.checkout), "rev-parse", "HEAD"], text=True).strip(),
                       "binary_sha256": None, "assembled_lock_sha256": None},
              "judge_commit": REVISION, "judge": {"repository": UPSTREAM, "commit": REVISION, "license": "MIT", "official_sdk": SDK_VERSION,
                  "requirements_sha256": digest(Path(__file__).with_name("requirements.txt"))},
              "roster": roster, "profiles": {"auth-on": {"conditional_not_applicable": ["auth.ignored-when-off"]}}, "unsupported_profiles": {},
              "inference": "Unmodified independent deterministic reference mock; API compatibility only, no inference-quality claim",
              "legs": {"auth-on-" + leg: {"status": "not-run", "ok": False, "raw": None, "sha256": None}
                       for leg in ("control", "negative", "subject")}}
    try:
        if result["host"]["commit"] != args.host_pin:
            raise RuntimeError("actual host source differs from BUSBAR_PIN")
        source, python = prepare(args)
        result["judge"].update(license_sha256=digest(source / "LICENSE"), spec_sha256=digest(source / "SPEC.md"))
        binary, composition = build_subject(args)
        result["host"].update(assembled_lock_sha256=composition["lock_sha256"], composition=composition)
        if exercise(args, source, python, binary, result):
            result["status"] = "pass"
    except Exception as error:
        result["reason"] = str(error)
        print(f"external Jev evaluation failed: {error}", file=sys.stderr)
    finally:
        result["counts"] = {"auth-on": result["legs"]["auth-on-subject"].get("accounting")
                            or not_run(roster["requirements"], "auth-on"),
                            "auth-off": result["unsupported_profiles"].get("auth-off", {}).get("accounting")
                            or not_run(roster["requirements"], "auth-off")}
        (args.out / "evaluation.json").write_text(json.dumps(result, indent=2) + "\n")
    return 0 if result["status"] == "pass" else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("checkout", "out", "work", "target"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--host-pin", required=True)
    args = parser.parse_args()
    def interrupted(_signum, _frame):
        raise KeyboardInterrupt
    signal.signal(signal.SIGTERM, interrupted)
    for name in ("checkout", "out", "work", "target"):
        setattr(args, name, getattr(args, name).resolve())
    args.out.mkdir(parents=True, exist_ok=True)
    return evaluation(args)


if __name__ == "__main__":
    raise SystemExit(main())
