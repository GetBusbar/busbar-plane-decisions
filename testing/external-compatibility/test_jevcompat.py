"""Result accounting must fail closed; the external suite judges the wire itself."""
import importlib.util
from pathlib import Path
import unittest
import json
import tempfile
from types import SimpleNamespace
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("external_jev", Path(__file__).with_name("jevcompat.py"))
jev = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(jev)


class Accounting(unittest.TestCase):
    def setUp(self):
        self.inventory = {"dropin.sdk-python": {"level": "MUST"},
                          "http.models": {"level": "SHOULD"}, "auth.bearer": {"level": "MUST"}}
        self.report = {"results": [{"id": key, "status": "skip" if key == "auth.bearer" else "pass"}
                                   for key in self.inventory], "summary": {"conformant": True}}

    def test_full_applicable_profile_retains_conditional_skip(self):
        got = jev.account(self.report, self.inventory)
        self.assertTrue(got["complete"])
        self.assertEqual(got["levels"]["MUST"], {"declared": 2, "owed": 1, "pass": 1, "fail": 0, "skip": 0})
        self.assertEqual(got["conditional_not_applicable"][0]["id"], "auth.bearer")

    def test_missing_sdk_never_qualifies(self):
        self.report["results"][0]["status"] = "skip"
        got = jev.account(self.report, self.inventory)
        self.assertFalse(got["complete"])
        self.assertEqual(got["missing"], ["dropin.sdk-python"])

    def test_should_failure_is_retained_even_when_upstream_musts_conform(self):
        self.report["results"][1]["status"] = "fail"
        got = jev.account(self.report, self.inventory)
        self.assertFalse(got["complete"])
        self.assertEqual(got["levels"]["SHOULD"]["fail"], 1)

    def test_absent_or_duplicated_requirements_are_refused(self):
        for rows in (self.report["results"][:-1], self.report["results"] * 2):
            with self.assertRaisesRegex(ValueError, "inventory"):
                jev.account({"results": rows}, self.inventory)

    def test_upstream_incomplete_result_is_not_relabelled(self):
        self.report["summary"]["conformant"] = False
        self.assertFalse(jev.account(self.report, self.inventory)["complete"])

    def test_authenticated_profile_does_not_waive_authentication_checks(self):
        inventory = {key: {"level": "MUST" if key in ("auth.bearer", "auth.ignored-when-off") else "SHOULD"}
                     for key in ("auth.bearer", "auth.ignored-when-off", "auth.missing", "auth.invalid")}
        report = {"results": [{"id": key, "status": "skip" if key == "auth.ignored-when-off" else "pass"}
                              for key in inventory], "summary": {"conformant": True}}
        self.assertTrue(jev.account(report, inventory, "auth-on")["complete"])
        report["results"][-1]["status"] = "skip"
        got = jev.account(report, inventory, "auth-on")
        self.assertFalse(got["complete"])
        self.assertEqual(got["missing"], ["auth.invalid"])

    def test_missing_external_tool_still_writes_complete_failure_accounting(self):
        with tempfile.TemporaryDirectory() as directory:
            args = SimpleNamespace(out=Path(directory), checkout=Path(directory),
                                   host_pin="a" * 40, work=Path(directory), target=Path(directory))
            with patch.object(jev.subprocess, "check_output", return_value="a" * 40), \
                 patch.object(jev, "prepare", side_effect=RuntimeError("published tool unavailable")):
                self.assertEqual(jev.evaluation(args), 1)
            report = json.loads((Path(directory) / "evaluation.json").read_text())
            self.assertEqual(report["status"], "fail")
            self.assertEqual(report["counts"]["auth-on"]["levels"]["MUST"]["owed"], 32)
            self.assertEqual(report["counts"]["auth-on"]["levels"]["SHOULD"]["owed"], 15)
            self.assertEqual(len(report["counts"]["auth-on"]["missing"]), 47)
            off = report["counts"]["auth-off"]
            self.assertFalse(off["complete"])
            self.assertEqual(off["status"], "not-run")
            self.assertEqual(off["levels"]["MUST"], {"declared": 33, "owed": 32, "pass": 0, "fail": 0, "skip": 32})
            self.assertEqual(off["levels"]["SHOULD"], {"declared": 15, "owed": 13, "pass": 0, "fail": 0, "skip": 13})
            self.assertTrue(all(leg["status"] == "not-run" for leg in report["legs"].values()))

    def test_composition_allows_only_candidate_plane_substitution(self):
        before = {"package": [{"name": "busbar-plane-decisions", "source": "git+immutable"},
                              {"name": "other", "version": "1"}]}
        after = {"package": [{"name": "busbar-plane-decisions"}, {"name": "other", "version": "1"}]}
        jev.verify_composition(before, after)
        after["package"][1]["version"] = "2"
        with self.assertRaisesRegex(ValueError, "unrelated dependency"):
            jev.verify_composition(before, after)
        with self.assertRaisesRegex(ValueError, "exactly the candidate"):
            jev.verify_composition(before, before)


class EngineeringDialectExpectations(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        path = Path(__file__).resolve().parents[1] / "jev-conformance" / "judge.py"
        cls.judge = jev.load_module("engineering_jev", path)

    def test_jev_and_nanojev_envelopes_are_distinct_and_strict(self):
        judge = self.judge
        for dialect, code in (("jev", "authentication_error"), ("nanojev", "invalid_request")):
            status, body = judge.reference_relay.refusal(401, "no key", dialect)
            self.assertEqual(status, 401)
            judge.judge_refused_before_dial(judge.Call(status, body, 0), 401, code, dialect)
            other = "jev" if dialect == "nanojev" else "nanojev"
            with self.assertRaises(judge.Red):
                judge.jev_refusal_code(body, other)

    def test_nanojev_keeps_existing_status_codes_and_words(self):
        for status, code in ((403, "unsupported_operation"), (404, "invalid_params"),
                             (429, "unsupported_operation"), (500, "internal")):
            got, body = self.judge.reference_relay.refusal(status, "same text", "nanojev")
            self.assertEqual(got, status)
            self.assertEqual(json.loads(body), {"error": {"code": code, "message": "same text"}})


if __name__ == "__main__":
    unittest.main()
