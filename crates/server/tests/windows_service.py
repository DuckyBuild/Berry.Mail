"""Exercise the release binary against SCM on an elevated Windows runner."""
import json
import os
from pathlib import Path
import shutil
import smtplib
import socket
import sqlite3
import ssl
import subprocess
import sys
import tempfile
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "benchmarks"))
from local_setup import first_delivery, verify_first_delivery


def run(*args, check=True):
    return subprocess.run(args, check=check, capture_output=True, text=True, timeout=150)


with tempfile.TemporaryDirectory(prefix="RMail service ", dir=os.environ["ProgramFiles"]) as folder:
    root = Path(folder)
    exe = root / "mailserver.exe"
    shutil.copy2(sys.argv[1], exe)
    data = root / "mail data"
    data.mkdir()
    cli = [exe, "--data-dir", data]
    occupied = socket.socket()
    occupied.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
    occupied.bind(("127.0.0.1", 0))
    occupied.listen()
    endpoint = f"127.0.0.1:{occupied.getsockname()[1]}"
    install = run(*cli, "--hostname", "service.example.org", "--smtp-listen", endpoint,
                  "--local-tls", "--https-listen", "127.0.0.1:0", "--imaps-listen", "127.0.0.1:0",
                  "--submissions-listen", "127.0.0.1:0", "service", "install")
    name = install.stdout.splitlines()[0].removeprefix("Installed ")
    assert name.startswith("RMail-"), install.stdout
    try:
        identity = f"NT SERVICE\\{name}"
        run("icacls", root, "/grant", f"{identity}:(OI)(CI)RX")
        run("icacls", data, "/inheritance:r", "/grant:r",
            "*S-1-5-32-544:(OI)(CI)F", "*S-1-5-18:(OI)(CI)F", f"{identity}:(OI)(CI)M")
        assert run(*cli, "service", "install", check=False).returncode != 0
        failed = run(*cli, "service", "start", check=False)
        assert failed.returncode != 0, failed.stdout
        assert run(*cli, "status", check=False).returncode == 3
        occupied.close()
        previous = root / "previous.exe"
        snapshot = root / "pre-update snapshot"
        for boot in range(2):
            run(*cli, "service", "start")
            run(*cli, "service", "start")
            assert run(*cli, "status").stdout.strip() == "Running"
            config = json.loads(run(*cli, "config").stdout)
            assert config["hostname"] == "service.example.org"
            listeners = {row["protocol"]: row["address"] for row in config["listeners"]}
            host, port = endpoint.rsplit(":", 1)
            assert listeners["smtp_starttls"] == endpoint
            context = ssl.create_default_context(cafile=str(data / "certificates/dashboard-local.pem"))
            if boot == 0:
                opener = urllib.request.build_opener(urllib.request.ProxyHandler({}),
                                                     urllib.request.HTTPSHandler(context=context))
                account, body, identity = first_delivery(opener, "https://" + listeners["https"] + "/api/", context)
            else:
                assert identity == verify_first_delivery(context, int(listeners["imaps"].rsplit(":", 1)[1]), account, body)
            with smtplib.SMTP(host, int(port), local_hostname="localhost", timeout=5) as smtp:
                assert smtp.ehlo()[0] == 250
            run(*cli, "service", "stop")
            assert run(*cli, "status", check=False).returncode == 3
            if boot == 0:
                run(*cli, "backup", snapshot)
                run(exe, "verify-backup", snapshot)
                shutil.copy2(exe, previous)
                staged = root / "staged.exe"
                shutil.copy2(sys.argv[1], staged)
                os.replace(staged, exe)
                assert run(exe, "version").stdout == run(previous, "version").stdout
        recovered = root / "recovered data"
        run(previous, "--data-dir", recovered, "restore", snapshot)
        assert "Damaged originals: 0" in run(previous, "--data-dir", recovered, "doctor").stdout
        run(*cli, "service", "start")
    finally:
        occupied.close()
        run(*cli, "service", "uninstall")
    assert run("sc.exe", "query", name, check=False).returncode == 1060
    db = data / "database" / "mailserver.db"
    assert db.is_file()
    with sqlite3.connect(db) as connection:
        assert connection.execute("PRAGMA integrity_check").fetchone() == ("ok",)
    connection.close()
