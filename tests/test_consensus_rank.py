"""Offline checks for the consensus_rank release example."""

import json
from pathlib import Path
import subprocess
import unittest


BINARY = Path(__file__).resolve().parents[1] / "target/release/examples/consensus_rank"
EMPTY = {"lexical": [], "hybrid": [], "structure": []}


def run(raw, *, check=True):
    return subprocess.run(
        [BINARY], input=raw, text=True, capture_output=True, check=check, timeout=5
    )


def rank(**lists):
    return json.loads(run(json.dumps(EMPTY | lists, indent=2)).stdout)


class ConsensusRankTest(unittest.TestCase):
    def test_weighted_top_five_and_lexical_anchor(self):
        result = rank(
            lexical=["one", "two", "three", "four", "five"],
            hybrid=["other", "five", "four"],
            structure=["other", "four", "five"],
        )
        self.assertEqual(result, {
            "rrf": ["four", "five", "one", "other", "two"],
            "anchor": ["one", "two", "three", "four", "five"],
        })

    def test_consensus_fills_after_skipping_anchors(self):
        result = rank(
            lexical=["a", "b", "c", "d", "e"],
            hybrid=["x", "b", "y"],
            structure=["x", "b", "y"],
        )
        self.assertEqual(result["rrf"], ["b", "a", "x", "c", "y"])
        self.assertEqual(result["anchor"], ["a", "b", "c", "x", "y"])

    def test_empty_and_short_lists_preserve_paths(self):
        self.assertEqual(rank(), {"rrf": [], "anchor": []})
        path = "src/caf\u00e9 file.rs"
        paths = [path, ".github/config", "README.md"]
        result = rank(lexical=[path], hybrid=paths, structure=[path])
        self.assertEqual(result, {"rrf": paths, "anchor": paths})

    def test_ties_follow_first_appearance(self):
        raw = json.dumps(EMPTY | {"hybrid": ["z", "a"], "structure": ["b", "c"]})
        output = run(raw).stdout
        self.assertEqual(output, run(raw).stdout)
        expected = ["z", "b", "a", "c"]
        self.assertEqual(json.loads(output), {"rrf": expected, "anchor": expected})

    def assert_rejected(self, raw):
        result = run(raw, check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")

    def test_requires_exactly_one_strict_object(self):
        for raw in [
            "", "{", "{}", "[[], [], []]", json.dumps(EMPTY) * 2,
            '{"lexical":[],"hybrid":[],"structure":[],"lexical":[]}',
            json.dumps(EMPTY | {"labels": []}),
        ]:
            with self.subTest(raw=raw):
                self.assert_rejected(raw)

    def test_validates_each_ranking(self):
        for key in EMPTY:
            for value in [None, "x", {}, [1], [False], ["a", "b", "a"], list("abcdef")]:
                with self.subTest(key=key, value=value):
                    self.assert_rejected(json.dumps(EMPTY | {key: value}))

    def test_rejects_invalid_paths(self):
        for path in [
            "", " ", ".", "..", "../x", "a/../b", "a/./b", "a//b", "a/",
            "/tmp/x", "C:/x", "C:x", "a\\b", "a\0b", "a\nb",
        ]:
            with self.subTest(path=path):
                self.assert_rejected(json.dumps(EMPTY | {"structure": ["ok", path]}))


if __name__ == "__main__":
    unittest.main()
