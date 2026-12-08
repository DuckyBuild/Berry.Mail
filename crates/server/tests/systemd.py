"""Run on Linux as a user with an active systemd user manager."""
import json
from pathlib import Path
import shutil
import smtplib
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "benchmarks"))
from local_setup import first_delivery, verify_first_delivery

source = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory(prefix="rmail-systemd-") as temp:
    root = Path(temp)
    binary = root / 'mail server %x "$USER"'
    data = root / "mail %u $HOME"
    shutil.copy2(source, binary)

    def cli(*args, check=True):
        return subprocess.run([binary, "--data-dir", data, *args], cwd=root,
                              capture_output=True, text=True, check=check, timeout=30)

    def check_smtp():
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            result = cli("config", check=False)
            if result.returncode == 0:
                cfg = json.loads(result.stdout)
                assert cfg["hostname"] == "service.test"
                endpoints = {row["protocol"]: row["address"] for row in cfg["listeners"]}
                port = int(endpoints["smtp_starttls"].rsplit(":", 1)[1])
                try:
                    with smtplib.SMTP("127.0.0.1", port, timeout=2) as smtp:
                        assert smtp.noop()[0] == 250
                    return endpoints
                except (OSError, smtplib.SMTPException):
                    pass
            time.sleep(0.2)
        raise AssertionError("Timed out waiting for the test SMTP listener")

    try:
        cli("service", "install", "--hostname", "service.test", "--smtp-listen", "127.0.0.1:0",
            "--local-tls", "--https-listen", "127.0.0.1:0", "--imaps-listen", "127.0.0.1:0",
            "--submissions-listen", "127.0.0.1:0")
        cli("service", "start")
        endpoints = check_smtp()
        context = ssl.create_default_context(cafile=str(data / "certificates/dashboard-local.pem"))
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}),
                                             urllib.request.HTTPSHandler(context=context))
        account, body, identity = first_delivery(opener, "https://" + endpoints["https"] + "/api/", context)
        cli("service", "stop")
        assert cli("status", check=False).returncode == 3
        cli("service", "start")
        endpoints = check_smtp()
        assert identity == verify_first_delivery(context, int(endpoints["imaps"].rsplit(":", 1)[1]), account, body)
    finally:
        cli("service", "uninstall")
    assert cli("status", check=False).returncode == 3
    assert (data / "database/mailserver.db").is_file()
