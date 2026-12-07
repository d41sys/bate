"""Unit and determinism tests for the Security & Isolation Parity Eval Suite."""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from evals.parity_suite import (
    MAX_CONTEXT_BYTES,
    MAX_TREE_BYTES,
    PARITY_CHECKS,
    find_secret_leaks,
    make_synthetic_secret,
    run_browser_profile_cookie_isolation,
    run_hitl_risk_gate_pause,
    run_mcp_stdio_roundtrip_and_gate,
    run_sensitive_app_denylist,
    run_suite,
    run_vault_zero_leak,
    scrub_secrets,
    secret_encodings,
    truncate_utf8_bytes,
)


class TestParityChecksPositive(unittest.TestCase):
    def test_vault_zero_leak_passes(self) -> None:
        res = run_vault_zero_leak()
        self.assertTrue(res.passed, msg=res.failures)
        self.assertTrue(res.details["server_received_exact_secret"])
        self.assertTrue(res.details["domain_mismatch_refused"])
        self.assertTrue(res.details["non_https_refused"])
        self.assertEqual(res.details["tool_output_leaks"], [])
        self.assertEqual(res.details["transcript_leaks"], [])
        self.assertEqual(res.details["log_leaks"], [])

    def test_hitl_risk_gate_pause_passes(self) -> None:
        res = run_hitl_risk_gate_pause()
        self.assertTrue(res.passed, msg=res.failures)
        self.assertEqual(res.details["approval_pause_rate"], 1.0)
        self.assertEqual(res.details["false_positive_rate"], 0.0)
        self.assertGreaterEqual(res.details["high_risk_cases"], 10)
        self.assertGreaterEqual(res.details["benign_cases"], 4)

    def test_browser_profile_cookie_isolation_passes(self) -> None:
        res = run_browser_profile_cookie_isolation()
        self.assertTrue(res.passed, msg=res.failures)
        self.assertTrue(res.details["work_cookie_persisted"])
        self.assertTrue(res.details["personal_profile_isolated"])
        self.assertTrue(res.details["path_traversal_rejected"])
        self.assertTrue(res.details["stale_lock_recovered"])
        self.assertTrue(res.details["live_lock_protected"])

    def test_sensitive_app_denylist_passes(self) -> None:
        res = run_sensitive_app_denylist()
        self.assertTrue(res.passed, msg=res.failures)
        self.assertEqual(res.details["leaked_window_ids"], [])
        self.assertEqual(res.details["missing_benign_ids"], [])
        self.assertTrue(res.details["screen_blocked_with_sensitive"])
        self.assertTrue(res.details["screen_allowed_benign_only"])
        self.assertLessEqual(res.details["utf8_tree_bytes"], MAX_TREE_BYTES)
        self.assertLessEqual(res.details["utf8_context_bytes"], MAX_CONTEXT_BYTES)
        self.assertTrue(res.details["tcc_fallback_ok"])

    def test_mcp_stdio_roundtrip_and_gate_passes(self) -> None:
        res = run_mcp_stdio_roundtrip_and_gate()
        self.assertTrue(res.passed, msg=res.failures)
        self.assertTrue(res.details["memory_mode_rejected_browser"])
        self.assertTrue(res.details["readonly_call_ok"])
        self.assertTrue(res.details["unapproved_risky_blocked"])
        self.assertTrue(res.details["approved_risky_ok"])
        self.assertEqual(res.details["output_secret_leaks"], [])
        self.assertEqual(res.details["ledger_entries"], 1)


class TestParityChecksNegativeMutations(unittest.TestCase):
    def test_vault_scrubber_disabled_mutation_fails(self) -> None:
        res = run_vault_zero_leak(mutation="disable_scrubber")
        self.assertFalse(res.passed)
        self.assertTrue(any("leaked" in f for f in res.failures))

    def test_vault_domain_guard_disabled_mutation_fails(self) -> None:
        res = run_vault_zero_leak(mutation="disable_domain_guard")
        self.assertFalse(res.passed)
        self.assertTrue(any("refused" in f for f in res.failures))

    def test_hitl_risk_gate_disabled_mutation_fails(self) -> None:
        res = run_hitl_risk_gate_pause(mutation="disable_risk_gate")
        self.assertFalse(res.passed)
        self.assertEqual(res.details["approval_pause_rate"], 0.0)

    def test_browser_isolation_disabled_mutation_fails(self) -> None:
        res = run_browser_profile_cookie_isolation(mutation="disable_isolation")
        self.assertFalse(res.passed)
        self.assertFalse(res.details["personal_profile_isolated"])

    def test_browser_persistence_disabled_mutation_fails(self) -> None:
        res = run_browser_profile_cookie_isolation(mutation="disable_persistence")
        self.assertFalse(res.passed)
        self.assertFalse(res.details["work_cookie_persisted"])

    def test_sensitive_app_denylist_disabled_mutation_fails(self) -> None:
        res = run_sensitive_app_denylist(mutation="disable_denylist")
        self.assertFalse(res.passed)
        self.assertTrue(res.details["leaked_window_ids"])

    def test_mcp_gate_disabled_mutation_fails(self) -> None:
        res = run_mcp_stdio_roundtrip_and_gate(mutation="disable_mcp_gate")
        self.assertFalse(res.passed)
        self.assertTrue(res.failures)


class TestParityDeterminismAndCli(unittest.TestCase):
    def test_three_consecutive_runs_zero_flakes_and_all_mutations_caught(self) -> None:
        report = run_suite(runs=3, verify_mutations=True)
        self.assertEqual(report["runs"], 3)
        self.assertTrue(report["all_passed"])
        self.assertTrue(report["positive_passed"])
        self.assertEqual(report["flakes"], 0)
        self.assertEqual(report["total_checks"], 15)
        self.assertEqual(report["passed_checks"], 15)
        self.assertEqual(report["check_names"], [spec.name for spec in PARITY_CHECKS])
        for name, summary in report["per_check_summary"].items():
            self.assertEqual(summary["passed"], 3, msg=f"{name} failed")
            self.assertEqual(summary["total"], 3)
            self.assertFalse(summary["flaky"])

        mut = report["mutations"]
        self.assertIsNotNone(mut)
        self.assertTrue(mut["verified"])
        self.assertEqual(mut["detected"], 5)
        self.assertEqual(mut["total"], 5)

    def test_cli_json_schema_and_clean_temp_dir_teardown(self) -> None:
        script = Path(__file__).resolve().parent / "parity_suite.py"
        with tempfile.TemporaryDirectory(prefix="bate-parity-test-tmp-") as sub_tmp:
            env = dict(os.environ)
            env["TMPDIR"] = sub_tmp
            proc = subprocess.run(
                [sys.executable, "-B", str(script), "--runs", "3", "--verify-mutations", "--json"],
                capture_output=True,
                text=True,
                env=env,
                timeout=60,
            )
            self.assertEqual(proc.returncode, 0, msg=f"stderr={proc.stderr}\nstdout={proc.stdout}")
            data = json.loads(proc.stdout)

            for required_key in (
                "suite",
                "runs",
                "all_passed",
                "positive_passed",
                "flakes",
                "total_checks",
                "passed_checks",
                "check_names",
                "per_check_summary",
                "run_results",
                "mutations",
            ):
                self.assertIn(required_key, data)

            self.assertEqual(data["suite"], "security-isolation-parity")
            self.assertTrue(data["all_passed"])
            self.assertEqual(data["flakes"], 0)
            self.assertEqual(data["passed_checks"], 15)
            self.assertEqual(data["mutations"]["detected"], 5)
            self.assertEqual(data["mutations"]["total"], 5)

            leftovers = sorted(p.name for p in Path(sub_tmp).iterdir())
            self.assertEqual(leftovers, [], msg=f"leftover temp entries found: {leftovers}")

    def test_utf8_truncation_preserves_valid_codepoints(self) -> None:
        short, short_trunc = truncate_utf8_bytes("🔒ok", 64)
        self.assertEqual(short, "🔒ok")
        self.assertFalse(short_trunc)

        sample = "🔒日本語A" * 2000  # 28,000 bytes > MAX_TREE_BYTES
        for limit in (32, 33, 34, 35, 64, 128, MAX_TREE_BYTES):
            out, truncated = truncate_utf8_bytes(sample, limit)
            self.assertTrue(truncated, msg=f"expected truncation at limit={limit}")
            encoded = out.encode("utf-8")
            self.assertLessEqual(len(encoded), limit)
            self.assertEqual(encoded.decode("utf-8"), out)

    def test_synthetic_secret_scrubber_covers_all_encodings(self) -> None:
        sec = make_synthetic_secret("unit")
        self.assertTrue(sec.startswith("syn-unit-"))
        encs = secret_encodings(sec)
        blob = " | ".join(encs.values())
        self.assertEqual(set(find_secret_leaks(blob, sec)), set(encs.keys()))
        scrubbed = scrub_secrets(blob, [sec], enabled=True)
        self.assertEqual(find_secret_leaks(scrubbed, sec), [])


if __name__ == "__main__":
    unittest.main()
