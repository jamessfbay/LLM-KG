"""Offline black-box contract checks for the source_rank example."""

import json
from pathlib import Path
import selectors
import subprocess
import unittest


BINARY = Path(__file__).resolve().parents[1] / "target/release/examples/source_rank"


def document(path, symbol="BuildIndex"):
    return {
        "path": path,
        "package": "index",
        "symbols": [symbol],
        "calls": [],
        "imports": [],
        "terms": [],
    }


@unittest.skipUnless(BINARY.is_file(), "build the source_rank release example first")
class SourceRankContractTests(unittest.TestCase):
    def exchange(self, lines):
        result = subprocess.run(
            [str(BINARY)], input="\n".join(lines) + "\n", text=True,
            capture_output=True, timeout=10, check=True,
        )
        return [json.loads(line) for line in result.stdout.splitlines()]

    def rank(self, docs, question="BuildIndex"):
        responses = self.exchange([json.dumps({"question": question, "docs": docs})])
        self.assertEqual(len(responses), 1)
        self.assertEqual(set(responses[0]), {"semantic", "graph"})
        return responses[0]

    def test_empty_docs(self):
        self.assertEqual(self.rank([]), {"semantic": [], "graph": []})

    def test_exact_identifier(self):
        docs = [document("src/other.go", "ParseRequest"), document("src/index.go")]
        for ranking in self.rank(docs).values():
            self.assertEqual(ranking[0], "src/index.go")

    def test_duplicate_paths_are_unique(self):
        docs = [document("src/a.go"), document("src/a.go"), document("src/b.go")]
        for ranking in self.rank(docs).values():
            self.assertEqual(len(ranking), 2)
            self.assertEqual(set(ranking), {"src/a.go", "src/b.go"})

    def test_top_five_and_stability(self):
        docs = [document("src/file_%d.go" % index) for index in range(9)]
        first = self.rank(docs)
        self.assertEqual(first, self.rank(docs))
        for ranking in first.values():
            self.assertEqual(len(ranking), 5)
            self.assertEqual(len(set(ranking)), 5)
            self.assertTrue(set(ranking) <= {doc["path"] for doc in docs})

    def test_resident_recovers_after_invalid_line(self):
        valid = json.dumps({"question": "BuildIndex", "docs": [document("src/a.go")]})
        responses = self.exchange([valid, "{broken", valid])
        self.assertEqual(len(responses), 3)
        self.assertEqual(responses[0], responses[2])
        self.assertEqual(responses[1], {"semantic": [], "graph": []})

    def test_flushes_before_stdin_closes(self):
        with subprocess.Popen([str(BINARY)], stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              text=True) as process:
            try:
                process.stdin.write(json.dumps({"question": "x", "docs": []}) + "\n")
                process.stdin.flush()
                with selectors.DefaultSelector() as selector:
                    selector.register(process.stdout, selectors.EVENT_READ)
                    self.assertTrue(selector.select(timeout=5), "response was not flushed")
                self.assertEqual(json.loads(process.stdout.readline()),
                                 {"semantic": [], "graph": []})
            finally:
                process.stdin.close()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()

    def test_invalid_document_types(self):
        invalid = document("src/a.go")
        invalid["symbols"] = "BuildIndex"
        self.assertEqual(self.rank([invalid]), {"semantic": [], "graph": []})

    def test_tests_and_vendor_are_downranked(self):
        docs = [document("src/index_test.go"), document("vendor/index.go"),
                document("src/index.go")]
        for ranking in self.rank(docs).values():
            self.assertEqual(ranking[0], "src/index.go")


if __name__ == "__main__":
    unittest.main()
