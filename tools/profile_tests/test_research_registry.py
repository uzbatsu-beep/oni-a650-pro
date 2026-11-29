"""Research inventory must not silently become a production profile catalog."""
import json
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


class ResearchRegistryTests(unittest.TestCase):
    def setUp(self):
        self.registry = json.loads(
            (ROOT / "research/source_registry/oni.json").read_text(encoding="utf-8")
        )

    def test_only_a650m_baseline(self):
        baseline = self.registry["baseline"]
        self.assertEqual(baseline["profile_id"], "oni.a650m.r3")
        self.assertEqual(baseline["runtime_status"], "legacy_embedded_only")
        self.assertEqual(baseline["profile_runtime_status"], "offline_validated")
        profile = json.loads((ROOT / baseline["profile_path"]).read_text(encoding="utf-8"))
        self.assertEqual(profile["profile_id"], baseline["profile_id"])
        self.assertEqual(profile["profile_version"], baseline["profile_version"])
        self.assertEqual(profile["device"]["model"], "A650M")

    def test_all_candidates_research_only(self):
        seen = {("ONI", "A650M")}
        for model in self.registry["candidates"]:
            with self.subTest(model=model["model"]):
                key = (model["manufacturer"], model["model"])
                self.assertNotIn(key, seen)
                seen.add(key)
                self.assertEqual(model["status"], "research_only")
                self.assertIs(model["evidence_complete"], False)
                self.assertEqual(model["admitted_operations"], [])
        self.assertGreater(len(seen), 1)

    def test_profile_files_stay_in_reviewed_boundary(self):
        paths = {
            p.relative_to(ROOT).as_posix()
            for p in (ROOT / "profiles").rglob("*.odp.json")
        }
        self.assertEqual(paths, {
            "profiles/oni-a650m-r3.odp.json",
            "profiles/examples/read-only.odp.json",
        })


if __name__ == "__main__":
    unittest.main()
