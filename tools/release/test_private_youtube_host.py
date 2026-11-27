"""Synthetic PE/NSIS test. No account access, credential reads, installer execution or network."""
import hashlib
import importlib.util
import ctypes
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location("private_youtube_host", Path(__file__).with_name("private_youtube_host.py"))
build = importlib.util.module_from_spec(spec)
spec.loader.exec_module(build)


class PrivateResource(unittest.TestCase):
    def test_bound_native_copy_is_the_bundled_host(self):
        client = "123-fixture.apps.googleusercontent.com"
        secret = "synthetic-value-for-native-test"
        wide = secret.encode("utf-16-le")
        expected = build.MAGIC + client.encode() + b"\0" + secret.encode()
        seven = build.seven_zip()
        with tempfile.TemporaryDirectory(prefix="rw-private-host-fixture-") as folder, \
                patch.object(build, "read", side_effect=AssertionError("A real credential read was requested.")):
            root = Path(folder)
            # Redirect every private path to this fixture before testing stage creation.
            with patch.dict(os.environ, {"LOCALAPPDATA": str(root)}):
                stage = root / "Reelwright/private-youtube-fixture"
                build.private_stage(stage, create=True)
                with self.assertRaises(ValueError):
                    build.private_stage(stage, create=True)
                with self.assertRaises(ValueError):
                    build.private_stage(root / "unsafe", create=True)
                build.private_stage(stage, create=False)
            source = stage / "public.exe"
            private = stage / "private.exe"
            (stage / "inert.cs").write_text("class Inert { static void Main() {} }", encoding="ascii")
            csc = Path(os.environ["SystemRoot"]) / "Microsoft.NET/Framework64/v4.0.30319/csc.exe"
            subprocess.run([csc, "/nologo", "/target:winexe", "/platform:x64", "/out:public.exe", "inert.cs"], cwd=stage, check=True)
            original = hashlib.sha256(source.read_bytes()).digest()
            self.assertTrue(build.matches_resource(source, None))
            for other, data in [(client + ".wrong", wide), (client, b"\x01\x00"), (client, b"\x00"),
                                (client, "space inside".encode("utf-16-le")), (client, bytes(1026))]:
                with self.assertRaises(ValueError):
                    build.embed(source, private, client, other, data)
                self.assertFalse(private.exists())
            # Drive the production CredReadW shape and cleanup through fake native
            # records. The outer mock prevents every accidental system vault call.
            with patch.object(build, "read", return_value=False):
                with self.assertRaisesRegex(ValueError, "unavailable"):
                    build.from_store(source, private, client)
            blob = (ctypes.c_ubyte * len(wide)).from_buffer_copy(wide)
            entry = build.Credential(kind=1, size=len(wide), blob=blob, user="wrong-registration")
            def fake_read(slot, kind, flags, out):
                self.assertEqual((slot, kind, flags), (build.SLOT, 1, 0))
                ctypes.cast(out, ctypes.POINTER(ctypes.POINTER(build.Credential)))[0] = ctypes.pointer(entry)
                return True
            with patch.object(build, "read", fake_read), patch.object(build, "free") as freed:
                with self.assertRaisesRegex(ValueError, "does not match"):
                    build.from_store(source, private, client)
                self.assertFalse(private.exists())
                entry.user = client
                build.from_store(source, private, client)
                self.assertEqual(freed.call_count, 2)
            self.assertTrue(build.matches_resource(private, expected))
            self.assertTrue(build.matches_resource(source, None))
            self.assertEqual(hashlib.sha256(source.read_bytes()).digest(), original)
            with self.assertRaises(FileExistsError):
                build.embed(source, private, client, client, wide)
            self.assertTrue(build.matches_resource(private, expected))
            with self.assertRaises(ValueError):
                build.embed(private, stage / "twice.exe", client, client, wide)
            makensis = Path(os.environ["ProgramFiles(x86)"]) / "NSIS/makensis.exe"
            for payload in ("public", "private"):
                script = stage / (payload + ".nsi")
                # The generated installer is opened only by the 7-Zip reader. No installer is executed.
                script.write_text(f'Name "Inert fixture"\nOutFile "setup-{payload}.exe"\nRequestExecutionLevel user\nSection\nSetOutPath "$INSTDIR"\nFile /oname=reelwright.exe "{payload}.exe"\nSectionEnd\n')
                subprocess.run([makensis, "/V1", str(script)], cwd=stage, check=True)
            bound = hashlib.sha256(private.read_bytes()).hexdigest()
            with self.assertRaisesRegex(ValueError, "did not bundle"):
                build.verify_installer(private, stage / "setup-public.exe", seven, bound)
            with self.assertRaisesRegex(ValueError, "changed during bundling"):
                build.verify_installer(source, stage / "setup-public.exe", seven, bound)
            build.verify_installer(private, stage / "setup-private.exe", seven, bound)
            print("Native PE source unchanged; resource 31051 matches. NSIS wrong member refused; patched member verified.")

    def test_raw_secret_environment_stops_before_any_build(self):
        path = Path(__file__).with_name("build.ps1")
        shell = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
        with tempfile.TemporaryDirectory() as tmp:
            stage = Path(tmp) / "unused"
            fixture = "synthetic-do-not-forward"
            env = {**os.environ, "RW_YOUTUBE_CLIENT_SECRET": fixture}
            process = subprocess.run([shell, "-NoProfile", "-NonInteractive", "-File", path, "-Stage", stage],
                                     env=env, capture_output=True, text=True, errors="replace", timeout=12)
            self.assertNotEqual(process.returncode, 0)
            self.assertIn("Remove RW_YOUTUBE_CLIENT_SECRET", process.stderr)
            self.assertNotIn(fixture, process.stderr + process.stdout)
            self.assertFalse(stage.exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
