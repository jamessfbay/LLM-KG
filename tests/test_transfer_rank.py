"""Black-box checks for the release example. No services or fixtures required."""

import json
from pathlib import Path
import subprocess
import unittest


BINARY = Path(__file__).resolve().parents[1] / "target/release/examples/transfer_rank"
ARMS = ["lexical", "structure", "hybrid", "coverage"]


def request(question, rows, prefix=(), limit=1):
    return {
        "question": question,
        "passages": [{"id": key, "text": text} for key, text in rows],
        "prefix": list(prefix),
        "limit": limit,
    }


def run(*items, check=True):
    return subprocess.run(
        [BINARY],
        input="".join(json.dumps(item) + "\n" for item in items),
        text=True,
        capture_output=True,
        check=check,
        timeout=10,
    )


class TransferRankTest(unittest.TestCase):
    def test_finqa_and_swe_batch(self):
        finance = request("Revenue in 2023?", [
            ("x", "Revenue in 2023"),
            ("y", "Revenue | 2023 | $42"),
            ("z", "Revenue | 2022 | $39"),
        ])
        code = request("Fix HTTPServer error", [
            ("http_server", "docs/index.md tests/other.py"),
            ("b", "src/config.py\nsrc/http_server.py"),
        ])
        first, second = map(json.loads, run(finance, code).stdout.splitlines())
        self.assertEqual(list(first), ARMS)
        self.assertEqual(first["lexical"], ["x"])
        self.assertEqual(first["structure"], ["y"])
        self.assertEqual(first["hybrid"], ["y"])
        self.assertEqual(second, {arm: ["b"] for arm in ARMS})

    def test_greedy_coverage_at_total_limit(self):
        prefix = ["e", "d", "c", "b", "a"]
        item = request("Europe revenue costs margin", [
            ("a", "Europe revenue"), ("b", ""), ("c", ""), ("d", ""), ("e", ""),
            ("f", "Europe revenue"), ("g", "costs"), ("h", "costs margin"),
            ("i", "margin"), ("j", "revenue growth"),
        ], prefix, 6)
        six, seven, five = map(json.loads, run(
            item, item | {"limit": 7}, item | {"limit": 5}
        ).stdout.splitlines())
        for arm in ARMS:
            self.assertEqual(six[arm][:5], prefix)
            self.assertEqual(len(set(six[arm])), 6)
            self.assertEqual(len(six[arm]), 6)
            self.assertEqual(five[arm], prefix)
        self.assertEqual(six["coverage"], prefix + ["h"])
        self.assertEqual(seven["coverage"], prefix + ["h", "j"])

    def test_empty_zero_and_stable_ties(self):
        item = request("tax", [("z", "tax"), ("a", "tax")], limit=99)
        batch = (request("tax", []), item | {"limit": 0}, item)
        output = run(*batch).stdout
        self.assertEqual(output, run(*batch).stdout)
        self.assertEqual(list(map(json.loads, output.splitlines())), [
            {arm: ids for arm in ARMS} for ids in ([], [], ["z", "a"])
        ])

    def test_invalid_record_stops_stream(self):
        valid = request("tax", [("x", "tax")])
        for change in [
            {"question": " "}, {"hits": {}}, {"prefix": ["missing"]},
            {"prefix": ["x", "x"], "limit": 2}, {"prefix": ["x"], "limit": 0},
            {"limit": -1}, {"limit": True}, {"limit": 1.5},
            {"passages": valid["passages"] * 2},
            {"passages": [{"id": " ", "text": ""}]},
            {"passages": [{"id": "a", "text": 3}]},
            {"passages": [{"id": "a", "text": "", "header": None}]},
            {"passages": [["a", "text"]]},
        ]:
            with self.subTest(change=change):
                result = run(valid, valid | change, valid, check=False)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("line 2", result.stderr)
                self.assertEqual(len(result.stdout.splitlines()), 1)


if __name__ == "__main__":
    unittest.main()
