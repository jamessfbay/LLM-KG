"""Synthetic offline contracts for claim evidence resolution."""

import copy
import hashlib
import itertools
import unittest

from tools.decision_graph import resolve


def digest(value):
    return hashlib.sha256(value.encode()).hexdigest()


def evidence(**changes):
    row = {
        "case": "case-1", "scope": "scope-1", "receipt": digest("receipt-1"),
        "source": "source-1", "claim": digest("claim-1"),
        "observed_at": 100, "expires_at": 200,
    }
    row.update(changes)
    return row


def decision(rows, now=150):
    return resolve(rows, "case-1", "scope-1", now)


class DecisionGraphTests(unittest.TestCase):
    def assert_hold(self, rows, reason, now=150):
        self.assertEqual(decision(rows, now), {
            "status": "hold", "reason": reason, "references": [],
        })

    def test_success_dedup_sort_and_purity(self):
        first = evidence()
        second = evidence(receipt=digest("receipt-2"), source="source-2")
        rows = [first, second, dict(first)]
        before = copy.deepcopy(rows)
        expected = {"status": "ok", "reason": "resolved",
                    "references": sorted({first["receipt"], second["receipt"]})}
        for order in itertools.permutations(rows):
            self.assertEqual(decision(list(order)), expected)
        self.assertEqual(rows, before)
        result = decision(rows)
        result["references"].clear()
        self.assertEqual(decision(rows), expected)

    def test_time_boundaries(self):
        for now in (100, 199):
            self.assertEqual(decision([evidence()], now)["status"], "ok")
        self.assert_hold([evidence()], "not_yet_valid", 99)
        for now in (200, 201):
            self.assert_hold([evidence()], "stale", now)
        self.assertEqual(decision([evidence(observed_at=-10, expires_at=1)], 0)
                         ["status"], "ok")

    def test_every_row_must_match_and_be_current(self):
        for changes, reason in (
            ({"case": "other"}, "case_mismatch"),
            ({"scope": "other"}, "scope_mismatch"),
            ({"observed_at": 151}, "not_yet_valid"),
            ({"expires_at": 150}, "stale"),
            ({"claim": digest("other")}, "claim_conflict"),
        ):
            with self.subTest(reason=reason):
                other = evidence(receipt=digest("receipt-2"), **changes)
                if reason == "claim_conflict":
                    self.assertEqual(decision([other])["status"], "ok")
                else:
                    self.assert_hold([other], reason)
                self.assert_hold([evidence(), other], reason)
                self.assert_hold([other, evidence()], reason)

    def test_reused_receipt_detects_every_metadata_difference(self):
        for field, value in (
            ("case", "other"), ("scope", "other"), ("source", "other"),
            ("claim", digest("other")), ("observed_at", 101), ("expires_at", 201),
        ):
            with self.subTest(field=field):
                rows = [evidence(), evidence(**{field: value})]
                self.assert_hold(rows, "receipt_conflict")
                self.assert_hold(list(reversed(rows)), "receipt_conflict")

    def test_multiple_failures_have_stable_priority(self):
        rows = [evidence(expires_at=149),
                evidence(receipt=digest("two"), observed_at=151),
                evidence(receipt=digest("three"), claim=digest("other"))]
        for order in itertools.permutations(rows):
            self.assert_hold(list(order), "not_yet_valid")

    def test_malformed_containers_and_schema(self):
        for rows in (None, {}, (), [], "rows", [None], [[]], [42]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                decision(rows)
        for field in evidence():
            row = evidence()
            del row[field]
            with self.subTest(missing=field), self.assertRaises(ValueError):
                decision([row])
        with self.assertRaises(ValueError):
            decision([evidence(extra="unexpected")])

    def test_malformed_field_values(self):
        invalid = {
            "case": ("", "  ", None, 1, []),
            "scope": ("", "\t", None, 1, []),
            "source": ("", "\n", None, 1, []),
            "receipt": ("", "a" * 63, "a" * 65, "A" * 64, "g" * 64,
                        "a" * 64 + "\n", None, 1, []),
            "claim": ("", "a" * 63, "a" * 65, "A" * 64, "g" * 64,
                      "a" * 64 + "\n", None, 1, []),
            "observed_at": (True, False, 100.0, "100", None, []),
            "expires_at": (True, False, 200.0, "200", None, []),
        }
        for field, values in invalid.items():
            for value in values:
                with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                    decision([evidence(**{field: value})])

    def test_malformed_query(self):
        for field in ("case", "scope", "now"):
            values = (None, [], True, 150.0, "150") if field == "now" else (
                None, [], 1, "", "  ")
            for value in values:
                query = {"case": "case-1", "scope": "scope-1", "now": 150}
                query[field] = value
                with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                    resolve([evidence()], **query)

    def test_full_validation_precedes_hold(self):
        for rows in ([evidence(case="other"), evidence(source=None)],
                     [evidence(source=None), evidence(case="other")]):
            with self.assertRaises(ValueError):
                decision(rows)


if __name__ == "__main__":
    unittest.main()
