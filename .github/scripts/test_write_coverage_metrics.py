import importlib.util
import json
import tempfile
import unittest
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("metrics", ROOT / ".github/scripts/write-coverage-metrics.py")
assert spec is not None
assert spec.loader is not None
metrics = importlib.util.module_from_spec(spec)
spec.loader.exec_module(metrics)


def summary(count: int, percent: float) -> dict[str, Any]:
    return {"data": [{"totals": {"lines": {"count": count, "covered": 0, "percent": percent}}}]}


class WriteCoverageMetricsTest(unittest.TestCase):
    def run_with(self, report: dict[str, Any]) -> dict[str, Any]:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "summary.json").write_text(json.dumps(report), encoding="utf-8")
            metrics.write_metrics(root / "summary.json", root / "out")
            return json.loads((root / "out" / "coverage.json").read_text())

    def test_writes_the_line_coverage_as_badge_metric(self) -> None:
        self.assertEqual(
            self.run_with(summary(200, 93.80868)),
            {"id": "coverage", "label": "coverage", "value": 93.81, "kind": "percent", "badge": True},
        )

    def test_reports_null_without_lines(self) -> None:
        self.assertIsNone(self.run_with(summary(0, 0))["value"])

    def test_rejects_a_summary_without_totals(self) -> None:
        with self.assertRaises(KeyError):
            self.run_with({"data": [{}]})


if __name__ == "__main__":
    unittest.main()
