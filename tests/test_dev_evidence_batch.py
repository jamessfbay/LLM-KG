"""Black-box parity with the two prebuilt release CLIs used by NOX."""

import json
from pathlib import Path
import subprocess
import unittest


RELEASE = Path(__file__).resolve().parents[1] / "target" / "release"
BATCH = RELEASE / "examples" / "dev_evidence_batch"


def ndjson(items):
    return b"".join(json.dumps(item).encode() + b"\n" for item in items)


def run(binary, items):
    return subprocess.run(
        [binary], input=ndjson(items), stdout=subprocess.PIPE, check=True, timeout=10
    ).stdout


def reference(pages):
    queries = []
    for page in pages:
        passages = [
            {"id": f"text_{i}", "text": text}
            for i, text in enumerate(page["pre_text"] + page["post_text"])
        ]
        for i, cells in enumerate(page["table"]):
            passages.append({
                "id": f"table_{i}",
                "text": " ".join(cells),
                "header": " ".join(page["table"][0]) if i else "",
            })
        queries.append([page["question"], passages])
    ranks = run(RELEASE / "examples" / "numeric_report", queries).splitlines()
    return run(RELEASE / "kg-evidence-probe", (
        {
            "question": page["question"],
            "before": page["pre_text"],
            "after": page["post_text"],
            "table": page["table"],
            "ranked": json.loads(rank)["numeric"],
        }
        for page, rank in zip(pages, ranks, strict=True)
    ))


class EvidenceBatchTest(unittest.TestCase):
    def test_ordered_observations_match_both_clis(self):
        mixed = {
            "question": "What percentage of total revenue was from Europe in 2023?",
            "pre_text": ["", "USD millions"],
            "post_text": ["Europe revenue rose 12%."],
            "table": [["Revenue", "2022", "2021"], ["Europe", "42", "31"],
                      ["West", "12", "14"], ["East", "20", "25"], ["Total", "74", "70"]],
        }
        pages = [
            mixed,
            {"question": "Sales?", "pre_text": ["Sales notes", "Sales 2020"],
             "post_text": ["Sales 23"], "table": []},
            {"question": "Missing?", "pre_text": [], "post_text": [], "table": []},
            {"question": "Units in 2024?", "pre_text": [], "post_text": [],
             "table": [["2024"], [], ["Units", "1951"]]},
            mixed,
        ]
        actual = run(BATCH, pages)
        self.assertEqual(len(actual.splitlines()), len(pages))
        self.assertEqual(actual, reference(pages))

    def test_invalid_pages_stop_before_later_observations(self):
        page = {"question": "Sales?", "pre_text": [], "post_text": [], "table": []}
        for invalid in ({"gold_inds": {}}, {"answer": "42"}, {"ranked": []},
                        {"question": " "}, {"table": [[42]]}):
            with self.subTest(invalid=invalid):
                result = subprocess.run(
                    [BATCH], input=ndjson([page | invalid, page]), capture_output=True, timeout=10
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, b"")
                self.assertIn(b"line 1", result.stderr)


if __name__ == "__main__":
    unittest.main()
