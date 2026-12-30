"""Offline contract tests for the repair graph."""

import copy
import hashlib
import json
import unittest

from tools.repair_graph import build_graph, related


def row(case, tags=(), repo="owner/repo", outcome="first"):
    return {
        "case": case,
        "repo": repo,
        "language": "go",
        "outcome": outcome,
        "evidence": hashlib.sha256(case.encode()).hexdigest(),
        "scope": "package",
        "failure_tags": list(tags),
    }


class RepairGraphTests(unittest.TestCase):
    def test_empty(self):
        graph = {"by_tag": {}, "by_repo": {}, "evidence": {}}
        self.assertEqual(build_graph([]), graph)
        self.assertEqual(related(graph, ["missing"], "owner/repo"), [])

    def test_exact_index_and_observed_outcomes(self):
        rows = [
            row("z", ["compile", "test"], outcome="failed"),
            row("a", ["compile"], outcome="model_retry"),
            row("b", outcome="assisted_retry"),
            row("c", ["test"], repo="other/repo"),
            row("u", ["hidden"], repo="hidden/repo", outcome="unverified"),
        ]
        before = copy.deepcopy(rows)
        graph = build_graph(iter(rows))
        self.assertEqual(graph, {
            "by_tag": {"compile": ["a", "z"], "test": ["c", "z"]},
            "by_repo": {"other/repo": ["c"], "owner/repo": ["a", "b", "z"]},
            "evidence": {r["case"]: r["evidence"] for r in rows[:-1]},
        })
        self.assertEqual(rows, before)
        self.assertEqual(json.dumps(graph), json.dumps(build_graph(reversed(rows))))

    def test_duplicate_ids_and_digests_even_if_unverified(self):
        for outcome in ("first", "unverified"):
            with self.subTest(outcome=outcome):
                first = row("a", outcome=outcome)
                duplicate_id = row("a")
                duplicate_id["evidence"] = row("b")["evidence"]
                duplicate_digest = row("b")
                duplicate_digest["evidence"] = first["evidence"]
                for duplicate in (duplicate_id, duplicate_digest):
                    with self.assertRaises(ValueError):
                        build_graph([first, duplicate])

    def test_invalid_outcomes(self):
        for outcome in ("success", "", "FIRST", None, []):
            with self.subTest(outcome=outcome), self.assertRaises(ValueError):
                build_graph([row("a", outcome=outcome)])

    def test_invalid_and_duplicate_tags(self):
        for tags in (["same", "same"], [""], ["Upper"], ["1tag"],
                     ["bad-tag"], ["a\n"], ["é"], [None]):
            for outcome in ("first", "unverified"):
                with self.subTest(tags=tags, outcome=outcome):
                    with self.assertRaises(ValueError):
                        build_graph([row("a", tags, outcome=outcome)])
        self.assertEqual(build_graph([row("a", ["a0_b", "a__"])])["by_tag"],
                         {"a0_b": ["a"], "a__": ["a"]})

    def test_related_ranking_exclusion_and_no_mutation(self):
        rows = [row("a", ["x"]), row("b", ["y"]), row("z", ["y", "x"]),
                row("excluded", ["x", "y"], repo="Other/Repo"),
                row("also_excluded", ["x"], repo="OTHER/REPO"),
                row("hidden", ["x"], outcome="unverified")]
        graph = build_graph(rows)
        before = copy.deepcopy(graph)
        tags = ["y", "x", "x", "unknown"]
        self.assertEqual(related(graph, tags, "other/repo"), [
            {"case": case, "shared": shared, "evidence": row(case)["evidence"]}
            for case, shared in (("z", ["x", "y"]), ("a", ["x"]), ("b", ["y"]))
        ])
        self.assertEqual(related(graph, [], "absent/repo"), [])
        self.assertEqual(related(graph, ["unknown"], "absent/repo"), [])
        self.assertEqual(graph, before)
        self.assertEqual(tags, ["y", "x", "x", "unknown"])

    def test_invalid_query_tag(self):
        with self.assertRaises(ValueError):
            related(build_graph([]), ["Bad"], "owner/repo")


if __name__ == "__main__":
    unittest.main()
