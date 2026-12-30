"""Offline black-box checks for the path_rank release example."""

import json
from pathlib import Path
import subprocess
import unittest


BINARY = Path(__file__).resolve().parents[1] / "target/release/examples/path_rank"
ARMS = ["lexical", "structure", "hybrid"]


def request(question, files, limit=5):
    return {"question": question, "files": files, "limit": limit}


def run(*items, check=True):
    return subprocess.run(
        [BINARY],
        input="".join(json.dumps(item) + "\n" for item in items),
        text=True,
        capture_output=True,
        check=check,
        timeout=20,
    )


class PathRankTest(unittest.TestCase):
    def test_full_git_path_and_suffix_references(self):
        target = "packages/视频 编辑/src/ScaleFrame.ts"
        files = ["ScaleFrame.ts", "src/ScaleFrame.ts", "other/ScaleFrame.ts", target,
                 target.lower(), target + ".bak"]
        batch = run(
            request(f"Thrown in /checkout/{target}:32:4", files, 1),
            request("See 'src/ScaleFrame.ts'", [files[2], target], 1),
            request("Check scale_frame.rs.", ["src/scale_frame.ts", "lib/scale_frame.rs"], 1),
        )
        full, suffix, rust = map(json.loads, batch.stdout.splitlines())
        self.assertEqual(list(full), ARMS)
        self.assertEqual(full["hybrid"], [target])
        self.assertEqual(suffix["hybrid"], [target])
        self.assertEqual(rust["hybrid"], ["lib/scale_frame.rs"])

    def test_rarity_and_identifier_structure(self):
        files = ["src/common.ts", "src/common.rs", "common/lib.rs", "src/unique.rs"]
        code = ["http/server/config.ts", "src/http_server.rs", "src/HTTPServer.test.ts"]
        first, second = map(json.loads, run(
            request("common unique", files, 1),
            request("Fix HTTPServer", code, 1),
        ).stdout.splitlines())
        self.assertEqual(first["lexical"], [files[-1]])
        self.assertEqual(second["structure"], [code[1]])
        self.assertEqual(second["hybrid"], [code[1]])

    def test_dedup_stable_ties_empty_and_zero(self):
        paths = ["z/a.rs", "a/a.rs", "src/$(echo hello).ts"]
        item = request("unrelated", [paths[0], *paths], 99)
        batch = (item, item | {"limit": 0}, item | {"files": []})
        output = run(*batch).stdout
        self.assertEqual(output, run(*batch).stdout)
        self.assertEqual(list(map(json.loads, output.splitlines())), [
            {arm: expected for arm in ARMS} for expected in (paths, [], [])
        ])

    def test_large_tree(self):
        target = "packages/renderer/src/scale-frame.ts"
        files = [f"packages/module-{i}/src/index.ts" for i in range(99_999)]
        result = json.loads(run(request("Fix scaleFrame", files + [target])).stdout)
        for arm in ARMS:
            self.assertEqual(result[arm], [target, *files[:4]])

    def test_invalid_line_stops_stream(self):
        valid = request("fix", ["src/lib.rs"])
        for change in [
            {"question": " "}, {"files": [""]}, {"files": ["nul\0here"]},
            {"files": [42]}, {"limit": -1}, {"limit": True}, {"limit": 1.5},
            {"labels": ["src/lib.rs"]},
        ]:
            with self.subTest(change=change):
                result = run(valid, valid | change, valid, check=False)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("line 2", result.stderr)
                self.assertEqual(len(result.stdout.splitlines()), 1)


if __name__ == "__main__":
    unittest.main()
