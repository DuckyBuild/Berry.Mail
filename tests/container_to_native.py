"""Restore a snapshot from a local Blueberry Mail Docker image into a disposable native instance."""
import imaplib
import json
import secrets
import sqlite3
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path

from native_upgrade import (
    create_accounts, create_domain, mailbox, mail_ports, provisioning_request, read_settings,
    running, session_cookie, signing_identity, submit,
)


def main(image, binary):
    name = "rmail-migration-" + uuid.uuid4().hex
    port_args = [arg for port in (8443, 1465, 1993) for arg in ("-p", f"127.0.0.1::{port}")]

    def command(*args):
        return subprocess.check_output(["docker", *args], text=True).strip()

    def port(number):
        return int(command("port", name, str(number)).rsplit(":", 1)[1])

    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        command("run", "--pull", "never", "--name", name, "-d", *port_args, image)
        try:
            deadline = time.monotonic() + 90
            while time.monotonic() < deadline:
                if command("inspect", "--format", "{{.State.Status}}", name) != "running":
                    raise RuntimeError("Source server exited during startup")
                if subprocess.run(["docker", "exec", name, "test", "-s", "data/keys/remote-setup.token"]).returncode == 0:
                    break
                time.sleep(0.2)
            else:
                raise RuntimeError("Source server did not finish bootstrap")
            cert = command("exec", name, "sed", "-n", "/^-----BEGIN CERTIFICATE-----$/,/^-----END CERTIFICATE-----$/p",
                           "data/certificates/dashboard-local.pem")
            tls = ssl.create_default_context(cadata=cert)
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), urllib.request.HTTPSHandler(context=tls))
            base = f"https://127.0.0.1:{port(8443)}/api/"
            while True:
                try:
                    with opener.open(base + "health", timeout=3) as response:
                        if response.status == 200:
                            break
                except (urllib.error.URLError, TimeoutError, ConnectionError):
                    pass
                if time.monotonic() >= deadline:
                    raise RuntimeError("Source HTTPS listener did not become ready")
                time.sleep(0.2)
            admin = {"login":"migration", "password":secrets.token_urlsafe(32)}
            token = command("exec", name, "cat", "data/keys/remote-setup.token")
            provisioning_request(opener, base, "setup", dict(admin, setup_token=token), 201)
            cookie = session_cookie(opener, base, admin)
            domain = create_domain(opener, base, cookie)
            dns_path = f"domains/{domain}/dns"
            config = {"hostname":"mail.benchmark.test", "ipv4":"8.8.8.8"}
            identity = signing_identity(provisioning_request(opener, base, dns_path, config, 200, cookie, method="PUT"))
            [account] = create_accounts(opener, base, cookie, 1, domain)
            ports = {"submission":port(1465), "imap":port(1993)}
            submit(ports, tls, account, "Before migration", bytes(range(256)))
            expected = mailbox(ports, tls, account, mark=True)
            command("exec", name, "mailserver", "backup", "data/backups/before-migration")
            snapshot = root / "snapshot"
            command("cp", name + ":/var/lib/rmail/data/backups/before-migration", str(snapshot))
        finally:
            command("rm", "--force", "--volumes", name)

        def schema(directory):
            with sqlite3.connect((directory / "database/mailserver.db").as_uri() + "?mode=ro", uri=True) as db:
                return db.execute("PRAGMA user_version").fetchone()[0]

        prior = schema(snapshot)
        restored = root / "restored"
        subprocess.run([binary, "--data-dir", restored, "restore", snapshot], check=True)
        with running(binary, restored) as (opener, base, tls):
            cookie = session_cookie(opener, base, admin)
            assert signing_identity(read_settings(opener, base, dns_path, cookie)) == identity
            ports = mail_ports(opener, base, session_cookie(opener, base, account))
            assert mailbox(ports, tls, account) == expected
            submit(ports, tls, account, "After migration")
        with running(binary, restored) as (opener, base, tls):
            ports = mail_ports(opener, base, session_cookie(opener, base, account))
            with imaplib.IMAP4_SSL("localhost", ports["imap"], ssl_context=tls, timeout=10) as client:
                client.login(account["login"], account["password"])
                assert client.select("INBOX", readonly=True) == ("OK", [b"2"])
                assert client.response("UIDVALIDITY")[1] == [expected[0]]
                status, [uids] = client.uid("SEARCH", None, "ALL")
                first, second = uids.split()
                assert status == "OK" and first == expected[1] and int(second) > int(first)
                status, rows = client.uid("FETCH", second, "(BODY.PEEK[TEXT])")
                assert status == "OK" and rows[0][1] == b"After migration\r\n"
        diagnostic = subprocess.check_output([binary, "--data-dir", restored, "doctor"], text=True)
        assert "Originals checked by size only (no stored SHA-256): 0" in diagnostic, diagnostic
        print(diagnostic, end="")
        print(json.dumps({"source_schema":prior, "restored_schema":schema(restored)}))


if __name__ == "__main__":
    main(sys.argv[1], Path(sys.argv[2]).resolve())
