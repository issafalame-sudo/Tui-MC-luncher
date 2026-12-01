import importlib.util
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("sync_features", ROOT / "scripts/sync_features.py")
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class RegistryTests(unittest.TestCase):
    def test_keeps_bullets_prose_examples_tables_and_constraints(self):
        source = "# Title\n\nMust not lose prose.\n- A feature.\n    tui-mc --help\n| Key | Meaning |\n|---|---|\n| Q | Quit |\n"
        output = MODULE.render(source, {})
        for identifier in ["AG-L0003", "AG-L0004", "AG-L0005", "AG-L0006", "AG-L0008"]:
            self.assertIn(identifier, output)
        self.assertIn("Not started", output)
        self.assertNotIn("AG-L0007", output)

    def test_stale_status_is_rejected(self):
        with self.assertRaises(ValueError):
            MODULE.render("# Title\nChanged.\n", {"AG-L0002": {"requirement": "Original.", "status": "Tested", "evidence": "test"}})

    def test_evidence_and_valid_status_are_required(self):
        for state, evidence in [("Done", "a test"), ("Tested", "")]:
            with self.assertRaises(ValueError):
                MODULE.render("# Title\nFeature.\n", {"AG-L0002": {"requirement": "Feature.", "status": state, "evidence": evidence}})

    def test_current_version_is_not_hardcoded(self):
        output = MODULE.render("# Title\nFeature.\n", {}, version="0.1.0-dev.2")
        self.assertIn("0.1.0-dev.2", output)
        self.assertNotIn("0.1.0-dev.1", output)


if __name__ == "__main__":
    unittest.main()
