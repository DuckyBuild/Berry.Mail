"""Exercise the native macOS CLI with an isolated data directory and launchd label."""
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import smtplib
import subprocess
import sys
import tempfile
import time

build = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory(prefix="rmail-agent-") as tmp:
    root = Path(tmp).resolve()
    binary = root / "mailserver"
    initial = Path(os.environ.get("RMAIL_PREVIOUS_BINARY", build)).resolve()
    shutil.copy2(initial, binary)
    home = root / "home"
    relative = "mail & <private>"
    data = root / relative
    env = dict(os.environ, HOME=str(home))

    def cli(*args, check=True):
        return subprocess.run([binary, "--data-dir", relative, *args], cwd=root, env=env,
                              capture_output=True, text=True, check=check, timeout=15)

    def wait_config(running):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            result = cli("config" if running else "status", check=False)
            if running and result.returncode == 0:
                return json.loads(result.stdout)
            if not running and result.returncode == 3:
                return
            time.sleep(0.1)
        log = data / "logs/service.log"
        raise AssertionError(f"Service state did not change: {result.stdout} {result.stderr} "
                             f"{log.read_text()[-2000:] if log.is_file() else 'no log'}")

    cli("--hostname", "service.test", "service", "install", "--smtp-listen", "127.0.0.1:0")
    [plist] = (home / "Library/LaunchAgents").glob("*.plist")
    original = plist.read_bytes()
    job = plistlib.loads(original)
    argv = job["ProgramArguments"]
    assert argv[:4] == [str(binary), "run", "--data-dir", str(data)], argv
    assert argv[argv.index("--smtp-listen")+1] == "127.0.0.1:0"
    assert argv[argv.index("--hostname")+1] == "service.test"
    assert job["WorkingDirectory"] == str(root) and job["RunAtLoad"]
    assert plist.stat().st_mode & 0o077 == 0
    assert cli("service", "install", check=False).returncode != 0
    assert plist.read_bytes() == original
    # Headless builders can still verify the generated property list.
    gui = f"gui/{os.getuid()}"
    if subprocess.run(["/bin/launchctl", "print", gui], capture_output=True).returncode == 0:
        try:
            cli("service", "start")
            config = wait_config(True)
            assert config["hostname"] == "service.test"
            assert [l["protocol"] for l in config["listeners"]] == ["smtp"]
            def smtp_port(snapshot):
                return int(snapshot["listeners"][0]["address"].rsplit(":", 1)[1])

            with smtplib.SMTP("127.0.0.1", smtp_port(config), timeout=5) as smtp:
                assert smtp.noop()[0] == 250
            cli("service", "start")
            # Only this temporary data directory's unique launchd label is signalled.
            target = f"{gui}/{job['Label']}"
            def pid():
                listing = subprocess.run(["/bin/launchctl","print",target], capture_output=True, text=True)
                match = re.search(r"^\s*pid = (\d+)$", listing.stdout, re.MULTILINE)
                return int(match[1]) if match else None

            original_pid = pid()
            assert original_pid is not None
            subprocess.run(["/bin/launchctl","kill","SIGKILL",target], check=True)
            deadline = time.monotonic() + 25
            while True:
                probe = cli("config",check=False)
                if probe.returncode == 0 and pid() not in (None, original_pid):
                    try:
                        with smtplib.SMTP("127.0.0.1",smtp_port(json.loads(probe.stdout)),timeout=2) as smtp:
                            if smtp.noop()[0] == 250:
                                break
                    except (OSError,smtplib.SMTPException):
                        pass
                assert time.monotonic() < deadline, "LaunchAgent did not resume SMTP after termination"
                time.sleep(0.2)
            cli("service", "stop")
            wait_config(False)
            def schema(report):
                return int(re.search(r"^Schema version: (\d+)$", report, re.MULTILINE)[1])

            previous_schema = schema(cli("doctor").stdout)
            snapshot = root / "pre-update backup"
            cli("backup", str(snapshot))
            cli("verify-backup", str(snapshot))
            previous = root / "previous executable"
            staged = root / "staged executable"
            shutil.copy2(binary, previous)
            shutil.copy2(build, staged)
            os.replace(staged, binary)
            cli("service", "start")
            refreshed = wait_config(True)
            with smtplib.SMTP("127.0.0.1", smtp_port(refreshed), timeout=5) as smtp:
                assert smtp.noop()[0] == 250
            restored = root / "rollback data"
            subprocess.run([previous, "--data-dir", restored, "restore", snapshot],
                           cwd=root, env=env, check=True, capture_output=True, timeout=30)
            report = subprocess.run([previous, "--data-dir", restored, "doctor"],
                                    cwd=root, env=env, check=True, capture_output=True,
                                    text=True, timeout=15)
            assert "Damaged originals: 0" in report.stdout
            assert schema(report.stdout) == previous_schema
            cli("service", "stop")
            wait_config(False)
            current_schema = schema(cli("doctor").stdout)
            assert current_schema >= previous_schema
            print(f"Service upgrade schema {previous_schema} -> {current_schema}, restored {previous_schema}")
        finally:
            cli("service", "uninstall")
        wait_config(False)
        assert not plist.exists()
        assert (data / "database/mailserver.db").is_file()
        cli("service", "uninstall")
