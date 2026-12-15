"""Smoke tests for the optional trainer after ./setup.sh."""

import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import teacher
import train
from benchmark import replay


class Distillation(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        teacher.verify()
        subprocess.run(
            [
                "cargo",
                "build",
                "--locked",
                "--release",
                "--features",
                "terllm",
                "--example",
                "replay",
            ],
            cwd=teacher.ROOT,
            check=True,
        )

    def test_fallback_uses_v5_selectively_and_keeps_compact_hits(self):
        cases = [
            dict(line="git st"),
            dict(line="echo useful", history=["echo useful marker"]),
            dict(line="cat README.md", files=["README.md"]),
            dict(line="echo --password private"),
            dict(line="podman "),
            dict(line="apt-get"),
        ]
        compact = [answer[0] for _, answer in replay(cases, "compact")]
        serial = [answer[0] for _, answer in replay(cases, "serial")]
        gated = [(s, invoked) for _, (s, _, invoked) in replay(cases, "fallback-stats")]
        self.assertEqual(compact, ["atus", " marker", "", "", "", ""])
        self.assertEqual(gated[:4], [(s, False) for s in compact[:4]])
        self.assertEqual(serial[4:], ["ps", " update"])
        self.assertEqual(gated[4:], [("ps", True), ("", True)])

    def test_rejects_other_weights(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / teacher.WEIGHTS.name
            path.write_bytes(b"wrong GGUF")
            with patch.object(teacher, "WEIGHTS", path), self.assertRaises(ValueError):
                teacher.verify()

    def test_v5_gets_only_the_prefix_and_context(self):
        row = dict(line="git st", history=[], group="routine", cmd="git stash")
        prompt = teacher.prompt(row)
        self.assertEqual(json.loads(prompt), dict(line="git st", history=[]))
        self.assertEqual(teacher.labels([row, row]), {prompt: "atus"})

    def test_soft_labels_cover_the_character_alphabet(self):
        outputs = teacher.labels([dict(line="git st"), dict(line="git ")], soft=True)
        for probabilities in outputs.values():
            self.assertEqual(len(probabilities), 96)
            self.assertTrue(all(0 <= p <= 1 for p in probabilities))
            self.assertAlmostEqual(sum(probabilities), 1, places=5)
        status = outputs[teacher.prompt(dict(line="git st"))]
        self.assertGreater(status[ord("a") - 31], 0.5)
        self.assertGreater(sum(p > 0 for p in status), 1)

    def test_hard_example_trace_has_a_row_for_each_prefix_and_stop(self):
        lines = ["git status", "git stash", "git status"]
        data = subprocess.run(
            [teacher.ROOT / "target/release/examples/replay", "--trace", teacher.WEIGHTS],
            input="\n".join(teacher.prompt(dict(line=line)) for line in lines),
            text=True,
            capture_output=True,
            check=True,
        )
        rows = [json.loads(item) for item in data.stdout.splitlines()]
        for cmd, trace in zip(lines, rows, strict=True):
            self.assertEqual(len(trace), len(cmd) + 1)
            for row in trace:
                self.assertEqual(len(row), 96)
                self.assertLessEqual(abs(sum(row) - 65535), 64)
        # The first logit has the same prompt even when the target changes.
        self.assertLess(max(abs(a - b) for a, b in zip(rows[0][0], rows[1][0])), 128)
        self.assertLess(max(abs(a - b) for a, b in zip(rows[0][-1], rows[-1][-1])), 128)
        self.assertGreater(rows[0][-1][0], 32767)

    def test_silence_is_distinct_from_missing_supervision(self):
        self.assertEqual(train.target_score("ash", "ash", None), 1)
        self.assertEqual(train.target_score("ash", "ash", ""), 0.65)
        self.assertEqual(train.target_score("atus", "ash", "atus"), 0.35)
        self.assertAlmostEqual(train.target_score("a", "ash", "atus"), 0.60)


if __name__ == "__main__":
    unittest.main()
