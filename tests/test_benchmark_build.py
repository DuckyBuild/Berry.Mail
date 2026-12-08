import hashlib
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "benchmarks"))
from idle_memory import measure_build


class BenchmarkBuildTest(unittest.TestCase):
    def test_report_identifies_running_build_during_rebuild(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / "mailserver"
            binary.write_bytes(b"original")

            def rebuild(snapshot):
                binary.write_bytes(b"replacement")
                self.assertEqual(snapshot.read_bytes(), b"original")
                return {"binary_bytes": snapshot.stat().st_size}

            with patch("idle_memory.measure", side_effect=rebuild):
                report = measure_build(binary)
            self.assertEqual(report["binary_bytes"], len(b"original"))
            self.assertEqual(report["binary_sha256"], hashlib.sha256(b"original").hexdigest())
