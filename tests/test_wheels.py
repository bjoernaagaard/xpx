"""Run the requested installation checks with the wheel environment's Python."""

import json
import subprocess
import sys
import sysconfig
import tempfile
import tomllib
import unittest
from importlib.metadata import distribution
from pathlib import Path


class Versions(unittest.TestCase):
    def test_extra_matches_both_wheels(self):
        version = tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
        for filename, name in (
            ("pyproject.toml", "xpx"),
            ("pyproject-typed.toml", "xpx-typed"),
        ):
            manifest = tomllib.loads(Path(filename).read_text())
            project = manifest["project"]
            self.assertEqual(project["name"], name)
            self.assertEqual(manifest["tool"]["maturin"]["manifest-path"], "Cargo.toml")
            self.assertIn("version", project["dynamic"])
            self.assertNotIn("version", project)
            if name == "xpx":
                self.assertEqual(
                    project["optional-dependencies"]["typed"], [f"xpx-typed=={version}"]
                )


RULE = "polars/polars-collect-in-loop"
SAMPLE = "tests/fixtures/curated/samples/polars/lazy.py"


def installed_binary(name):
    scripts = Path(sysconfig.get_path("scripts"))
    [binary] = [
        path
        for path in distribution(name).files
        if path.locate().parent.resolve() == scripts.resolve()
    ]
    expected = name + ".exe" if sys.platform == "win32" else name
    if binary.name != expected:
        raise AssertionError(f"{name} installed {binary.name}, expected {expected}")
    return scripts / expected


class PureWheel(unittest.TestCase):
    def test_pure(self):
        exe = installed_binary("xpx")
        subprocess.run([exe, "--version"], check=True)
        subprocess.run([exe, "rules"], stdout=subprocess.DEVNULL, check=True)
        rejected = subprocess.run(
            [exe, "check", "--select", RULE, SAMPLE],
            check=False,
            text=True,
            capture_output=True,
        )
        self.assertEqual(rejected.returncode, 2, rejected)
        self.assertIn("xpx-typed", rejected.stderr)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp, "smoke.py")
            path.write_text(
                "from arch import arch_model\n\ndef run(y):\n"
                "    res = arch_model(y).fit(disp='off')\n"
                "    return res.forecast(horizon=3, reindex=False)\n"
            )
            rule = "arch/reindex-is-default"
            check = [exe, "check", "--select", rule, path]
            result = subprocess.run(
                [*check, "--format", "json"], check=False, capture_output=True
            )
            self.assertEqual(result.returncode, 1, result)
            self.assertEqual(json.loads(result.stdout)[0]["rule"], rule)
            subprocess.run([*check, "--fix", "--unsafe-fixes"], check=True)
            subprocess.run(check, check=True)


class TypedWheel(unittest.TestCase):
    def test_typed(self):
        exe = installed_binary("xpx-typed")
        subprocess.run([exe, "--version"], check=True)
        result = subprocess.run(
            [exe, "check", "--select", RULE, "--format", "json", SAMPLE],
            check=False,
            text=True,
            capture_output=True,
        )
        self.assertEqual(result.returncode, 1, result)
        [finding] = json.loads(result.stdout)
        self.assertEqual(finding["rule"], RULE)
        self.assertTrue(finding["evidence"][0]["matched"])

    def test_licenses(self):
        metadata = distribution("xpx-typed")
        for name in ("LICENSE", "LICENSE-TYPESHED"):
            [license_file] = [path for path in metadata.files if path.name == name]
            self.assertEqual(license_file.read_binary(), Path(name).read_bytes())


if __name__ == "__main__":
    unittest.main()
