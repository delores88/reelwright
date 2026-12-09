"""The build guard both ways: with RW_BUILD_GUARD naming a guard script the command runs through it, and
with RW_BUILD_GUARD unset (the build PC) it runs directly. A real PowerShell dot-sources build-guard.ps1,
as package.ps1 does; the guard here is a small stand-in that records what it was asked to run."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
GUARD = HERE / "build-guard.ps1"
# A guard as the laptop's is used: `python -I <guard> -- <command...>`. It records the command, then runs it
# and exits with its code.
STAND_IN = """import os, subprocess, sys
i = sys.argv.index("--")
with open(os.environ["RW_TEST_GUARD_LOG"], "a", encoding="utf-8") as log:
    log.write(" ".join(sys.argv[i + 1:]) + "\\n")
sys.exit(subprocess.call(sys.argv[i + 1:]))
"""


def run(command, guard=None, log=None):
    env = {k: v for k, v in os.environ.items() if k != "RW_BUILD_GUARD"}
    if guard is not None:
        env["RW_BUILD_GUARD"] = str(guard)
    if log is not None:
        env["RW_TEST_GUARD_LOG"] = str(log)
    # The stand-in runs on the same Python as this test.
    env["PATH"] = str(Path(sys.executable).parent) + os.pathsep + env.get("PATH", "")
    script = f". '{GUARD}'; {command}; exit $LASTEXITCODE"
    return subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", script], env=env, capture_output=True, text=True)


class BuildGuard(unittest.TestCase):
    def test_without_a_guard_the_command_runs_directly(self):
        with tempfile.TemporaryDirectory(prefix="rw-guard-") as d:
            log = Path(d) / "guard.log"
            out = run("Invoke-Guarded cmd /c echo built", log=log)
            self.assertEqual(out.returncode, 0, out.stderr)
            self.assertEqual(out.stdout.strip(), "built")
            self.assertFalse(log.exists(), "a guard ran though RW_BUILD_GUARD was unset")
            # The command's own exit code reaches package.ps1's Check.
            self.assertEqual(run("Invoke-Guarded cmd /c exit 3", log=log).returncode, 3)

    def test_with_a_guard_the_command_runs_through_it(self):
        with tempfile.TemporaryDirectory(prefix="rw-guard-") as d:
            guard, log = Path(d) / "guard.py", Path(d) / "guard.log"
            guard.write_text(STAND_IN, encoding="utf-8")
            out = run("Invoke-Guarded cmd /c echo built", guard=guard, log=log)
            self.assertEqual(out.returncode, 0, out.stderr)
            self.assertEqual(out.stdout.strip(), "built")
            self.assertEqual(log.read_text(encoding="utf-8").splitlines(), ["cmd /c echo built"])
            self.assertEqual(run("Invoke-Guarded cmd /c exit 3", guard=guard, log=log).returncode, 3)
            self.assertEqual(log.read_text(encoding="utf-8").splitlines(), ["cmd /c echo built", "cmd /c exit 3"])

    def test_a_guard_that_is_not_there_stops_the_build(self):
        with tempfile.TemporaryDirectory(prefix="rw-guard-") as d:
            out = run("Invoke-Guarded cmd /c echo built", guard=Path(d) / "missing.py")
            self.assertNotEqual(out.returncode, 0)
            self.assertNotIn("built", out.stdout)
            self.assertIn("RW_BUILD_GUARD names", out.stderr)

    def test_the_release_scripts_name_their_sibling_scripts_exactly(self):
        # package.ps1 once dot-sourced the guard through a path whose backslash-b had become a backspace
        # character, so packaging stopped before it began. No release script may hold a control character,
        # and every sibling script one names through $PSScriptRoot must exist.
        import re
        control = re.compile(rb"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]")
        sibling = re.compile(r"\$PSScriptRoot\\([\w.-]+\.ps1)")
        for script in sorted(HERE.glob("*.ps1")):
            data = script.read_bytes()
            self.assertIsNone(control.search(data), f"{script.name} holds a control character")
            for name in sibling.findall(data.decode("utf-8")):
                self.assertTrue((HERE / name).is_file(), f"{script.name} names {name}, which is not there")
        self.assertIn('. "$PSScriptRoot\\build-guard.ps1"', (HERE / "package.ps1").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main(verbosity=2)
