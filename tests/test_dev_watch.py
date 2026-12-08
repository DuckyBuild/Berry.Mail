"""Exercise the development supervisor without changing a running workspace."""
import os
import signal
import runpy
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / "scripts/dev_watch.py"


def wait_for(check, timeout=12):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if check():
            return
        time.sleep(0.1)
    raise AssertionError("Timed out waiting for development supervisor")


class ListenerTests(unittest.TestCase):
    @unittest.skipUnless(os.name == "nt", "Uses a Windows npm.cmd launcher")
    def test_build_uses_windows_npm_launcher(self):
        module = runpy.run_path(str(SCRIPT))
        watch = module["watch"]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            launcher = root / "npm.cmd"
            launcher.write_text("@echo off\necho %* >> calls.txt\n")
            env = {"PATH": str(root), "PATHEXT": ".CMD;.EXE"}
            with patch.dict(os.environ, env), patch.dict(watch.__globals__, ROOT=root, FRONT=root,
                                                         BINARY=root / "missing.exe"):
                with patch.object(time, "sleep", side_effect=KeyboardInterrupt):
                    with self.assertRaises(KeyboardInterrupt):
                        watch()
            self.assertEqual([line.strip() for line in (root / "calls.txt").read_text().splitlines()],
                             ["ci", "run build"])

    def test_tailnet_tls_listeners_and_loopback_default(self):
        command = runpy.run_path(str(SCRIPT))["server_command"]
        with patch.dict(os.environ, {"RMAIL_TAILSCALE_IPV4": "100.64.2.1", "RMAIL_TAILSCALE_SMTP_PORT": ""}):
            args = command()
            for flag, port in [("--https-listen", 8443), ("--imaps-listen", 1993),
                               ("--submissions-listen", 1465)]:
                self.assertEqual(args[args.index(flag) + 1], f"100.64.2.1:{port}")
            self.assertNotIn("--smtp-listen", args)
            os.environ["RMAIL_TAILSCALE_SMTP_PORT"] = "2525"
            args = command()
            self.assertEqual(args[args.index("--smtp-listen") + 1], "100.64.2.1:2525")
            for invalid in ["0", "65536", "smtp"]:
                os.environ["RMAIL_TAILSCALE_SMTP_PORT"] = invalid
                with self.assertRaises(ValueError):
                    command()
            os.environ["RMAIL_TAILSCALE_SMTP_PORT"] = "2525"
            os.environ["RMAIL_TAILSCALE_IPV4"] = "192.168.1.10"
            with self.assertRaises(ValueError):
                command()
            del os.environ["RMAIL_TAILSCALE_IPV4"]
            self.assertEqual(command()[-2:], ["--https-listen", "127.0.0.1:8443"])
            self.assertNotIn("--submissions-listen", command())
            self.assertNotIn("--smtp-listen", command())


@unittest.skipUnless(os.name == "posix", "Uses POSIX shell build fixtures")
class DevWatchTest(unittest.TestCase):
    def test_failed_build_keeps_previous_process_until_success(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ("scripts", "frontend", "tools", "target/release"):
                (root / name).mkdir(parents=True)
            script = root / "scripts/dev_watch.py"
            script.write_bytes(SCRIPT.read_bytes())
            source = root / "Cargo.toml"
            source.write_text("good")
            for name, shell in {
                "tools/npm": "exit 0",
                "tools/cargo": "if [ -f hold ]; then touch deferred; exit 1; fi\nif grep -q broken Cargo.toml; then touch rejected; exit 1; fi",
                "target/release/mailserver": 'if [ "$1" = version ]; then if [ -f busy ]; then touch checked; exit 1; fi; exit 0; fi; echo $$ >> started; exec sleep 120',
            }.items():
                path = root / name
                path.write_text("#!/bin/sh\n" + shell + "\n")
                path.chmod(0o700)
            env = dict(os.environ, PATH=str(root / "tools") + ":" + os.environ["PATH"])
            proc = subprocess.Popen([sys.executable, script], cwd=root, env=env)
            started = root / "started"
            try:
                wait_for(lambda: started.exists() and started.read_text().strip())
                first = int(started.read_text())
                source.write_text("broken")
                wait_for((root / "rejected").exists)
                os.kill(first, 0)
                binary = root / "target/release/mailserver"
                contents = binary.read_bytes()
                binary.write_text("invalid executable")
                source.write_text("cargo reported success")
                time.sleep(3)
                os.kill(first, 0)
                self.assertEqual(started.read_text().splitlines(), [str(first)])
                binary.write_bytes(contents)
                busy = root / "busy"
                busy.touch()
                source.write_text("good again")
                wait_for((root / "checked").exists)
                os.kill(first, 0)
                busy.unlink()
                wait_for(lambda: len(started.read_text().splitlines()) == 2, timeout=18)
                with self.assertRaises(ProcessLookupError):
                    os.kill(first, 0)
                second = int(started.read_text().splitlines()[-1])
                hold = root / "hold"
                hold.touch()
                source.write_text("transient build failure")
                wait_for((root / "deferred").exists)
                # A concurrent build can replace the executable while this build is failing.
                replacement = binary.with_suffix(".new")
                replacement.write_bytes(contents)
                replacement.chmod(0o700)
                replacement.replace(binary)
                time.sleep(3)
                self.assertEqual(started.read_text().splitlines(), [str(first), str(second)])
                os.kill(second, 0)
                hold.unlink()
                wait_for(lambda: len(started.read_text().splitlines()) == 3, timeout=20)
                with self.assertRaises(ProcessLookupError):
                    os.kill(second, 0)
            finally:
                proc.send_signal(signal.SIGTERM)
                proc.wait(timeout=10)
            with self.assertRaises(ProcessLookupError):
                os.kill(int(started.read_text().splitlines()[-1]), 0)


if __name__ == "__main__":
    unittest.main()
