"""Build a disposable Compose project and verify delivery survives recreation."""
import http.client
import imaplib
import json
import os
from pathlib import Path
import secrets
import smtplib
import ssl
import subprocess
import tempfile
import uuid

ROOT = Path(__file__).resolve().parents[1]
project = "rmail-test-" + uuid.uuid4().hex[:12]
env = dict(os.environ)
env["BLUEBERRY_MAIL_SETUP_TOKEN"] = secrets.token_hex(32)
for protocol in ["HTTPS", "SMTP", "SUBMISSION", "SMTPS", "IMAP", "IMAPS"]:
    env[f"BLUEBERRY_MAIL_{protocol}_PORT"] = "0"


def compose(*args, capture=False, override=None):
    files = ["-f", str(ROOT / "compose.yaml")]
    if override:
        files += ["-f", str(override)]
    return subprocess.run(["docker", "compose", "-p", project, *files, *args], cwd=ROOT, env=env,
                          check=True, stdout=subprocess.PIPE if capture else None, text=True).stdout


def inside(*args):
    return compose("exec", "-T", "mailserver", *args, capture=True).strip()


def port(internal):
    return int(compose("port", "mailserver", str(internal), capture=True).strip().rsplit(":", 1)[1])


def api(method, path, expected, body=None, cookie=None):
    conn = http.client.HTTPSConnection("127.0.0.1", port(8443), context=context, timeout=10)
    headers = {"Content-Type": "application/json", "X-RMail-Request": "1"}
    if cookie:
        headers["Cookie"] = cookie
    try:
        conn.request(method, "/api/" + path, json.dumps(body) if body is not None else None, headers)
        response = conn.getresponse()
        assert response.status == expected, (method, path, response.status)
        raw = response.read()
        return json.loads(raw) if raw else None, response.getheader("Set-Cookie", "").split(";")[0]
    finally:
        conn.close()


def read_inbox(expected_bodies, starttls=False):
    expected = len(expected_bodies)
    connection = (imaplib.IMAP4("127.0.0.1", port(1143), timeout=10) if starttls else
                  imaplib.IMAP4_SSL("127.0.0.1", port(1993), ssl_context=context, timeout=10))
    with connection as imap:
        if starttls:
            imap.starttls(context)
        imap.login(address, password)
        assert imap.select("INBOX", readonly=True) == ("OK", [str(expected).encode()])
        validity, = imap.response("UIDVALIDITY")[1]
        status, rows = imap.uid("SEARCH", None, "ALL")
        assert status == "OK" and int(validity) > 0
        uids = [int(uid) for uid in rows[0].split()]
        assert len(uids) == len(set(uids)) == expected
        for uid, body in zip(uids, expected_bodies):
            status, parts = imap.uid("FETCH", str(uid), "(BODY.PEEK[TEXT])")
            assert status == "OK" and parts[0][1] == body + b"\r\n", (uid, status)
        return int(validity), uids


def verify_runtime():
    architecture = inside("dpkg", "--print-architecture")
    machines = {"amd64": ["3e", "00"], "arm64": ["b7", "00"]}
    assert architecture in machines, architecture
    if expected := env.get("RMAIL_EXPECT_ARCH"):
        assert architecture == expected, (architecture, expected)
    # Check the executable itself, even on builders that can emulate a foreign binary.
    machine = inside("od", "-An", "-tx1", "-j18", "-N2", "/usr/local/bin/mailserver").split()
    assert machine == machines[architecture], machine
    assert inside("id", "-u") == "10001"
    assert inside("mailserver", "status") == "Running"


try:
    previous = env.get("RMAIL_PREVIOUS_IMAGE")
    if previous:
        compose("build", "mailserver")
        with tempfile.TemporaryDirectory() as temporary:
            override = Path(temporary) / "previous.json"
            override.write_text(json.dumps({"services": {"mailserver": {"image": previous}}}))
            compose("up", "-d", "--no-build", "--pull", "never", "--wait", "--wait-timeout", "120", override=override)
        previous_binary = inside("sha256sum", "/usr/local/bin/mailserver").split()[0]
    else:
        compose("up", "-d", "--build", "--wait", "--wait-timeout", "120")
    verify_runtime()

    # Extract just the public leaf from the server's combined identity PEM.
    public = inside("sed", "-n", "/^-----BEGIN CERTIFICATE-----$/,/^-----END CERTIFICATE-----$/p",
                    "data/certificates/dashboard-local.pem")
    context = ssl.create_default_context(cadata=public)
    token = inside("cat", "data/keys/remote-setup.token")
    if not previous:
        assert token == env["BLUEBERRY_MAIL_SETUP_TOKEN"]
    admin = {"login": "admin", "password": secrets.token_urlsafe(32)}
    api("POST", "setup", 403, admin)
    api("POST", "setup", 201, dict(admin, setup_token=token))
    _, cookie = api("POST", "session", 204, admin)
    domain, _ = api("POST", "domains", 201, {"name": "compose.example"}, cookie)
    password = secrets.token_urlsafe(32)
    api("POST", f"domains/{domain['id']}/accounts", 201, {"local":"test", "password":password}, cookie)
    address = "test@compose.example"
    with smtplib.SMTP("127.0.0.1", port(2525), timeout=10) as smtp:
        assert smtp.ehlo()[0] == 250 and not smtp.has_extn("auth")
        assert smtp.mail("sender@example.net")[0] == 250
        assert smtp.rcpt("remote@external.invalid")[0] == 550
        assert smtp.rset()[0] == 250
        smtp.starttls(context=context)
        assert smtp.ehlo()[0] == 250
        assert smtp.mail("sender@example.net")[0] == 250
        assert smtp.rcpt("remote@external.invalid")[0] == 550
        assert smtp.rset()[0] == 250
        smtp.sendmail("sender@example.net", address, "Subject: Compose test\r\n\r\nPersistent mail\r\n")
    backup = "data/backups/smoke"
    inside("mailserver", "backup", backup)
    assert inside("mailserver", "verify-backup", backup) == "Backup verified"
    snapshot_bodies = [b"Persistent mail"]
    original_mailbox = read_inbox(snapshot_bodies)
    bodies = snapshot_bodies.copy()
    for tls_port, body in [(1587, "STARTTLS submission"), (1465, "Implicit TLS submission")]:
        connection = (smtplib.SMTP("127.0.0.1", port(tls_port), timeout=10) if tls_port == 1587 else
                      smtplib.SMTP_SSL("127.0.0.1", port(tls_port), context=context, timeout=10))
        with connection as smtp:
            if tls_port == 1587:
                assert smtp.ehlo()[0] == 250 and not smtp.has_extn("auth")
                assert smtp.docmd("AUTH", "PLAIN")[0] == 538
                smtp.starttls(context=context)
            assert smtp.ehlo()[0] == 250 and smtp.has_extn("auth")
            assert smtp.mail(address)[0] == 530
            smtp.login(address, password)
            assert smtp.mail("other@compose.example")[0] == 553
            message = f"From: {address}\r\nTo: {address}\r\nSubject: After snapshot\r\n\r\n{body}\r\n"
            assert smtp.sendmail(address, address, message) == {}
        bodies.append(body.encode("ascii"))
    before_restart = read_inbox(bodies, starttls=True)
    compose("up", "-d", "--force-recreate", "--wait", "--wait-timeout", "120")
    verify_runtime()
    if previous:
        assert inside("sha256sum", "/usr/local/bin/mailserver").split()[0] != previous_binary, "Expected a different executable after upgrade"
    container_id = compose("ps", "-q", "mailserver", capture=True).strip()
    health_test = json.loads(subprocess.check_output(
        ["docker", "inspect", "--format", "{{json .Config.Healthcheck.Test}}", container_id],
        env=env, text=True))
    assert health_test[0] == "CMD-SHELL"
    inside("env", "HTTPS_PROXY=http://127.0.0.1:1", "https_proxy=http://127.0.0.1:1",
           "NO_PROXY=", "no_proxy=", "sh", "-ec", health_test[1])
    export_path = env.get("RMAIL_TESTED_IMAGE_TAR")
    if export_path:
        if env.get("GITHUB_REF_TYPE") == "tag":
            assert "v" + inside("mailserver", "version").removeprefix("Blueberry Mail ") == env["GITHUB_REF_NAME"]
        image = subprocess.check_output(["docker", "inspect", "--format", "{{.Image}}", container_id], text=True).strip()
        # Retain the exact tested filesystem when Compose removes its disposable project.
        subprocess.run(["docker", "image", "save", "--output", export_path + ".partial", image], check=True)
    assert api("GET", "health", 200)[0]["status"] == "ready"
    assert read_inbox(bodies) == before_restart
    api("GET", "session", 200, cookie=cookie)
    recovered = "data/recovered"
    with tempfile.TemporaryDirectory() as temporary:
        override = Path(temporary) / "restore.json"
        override.write_text(json.dumps({
            "volumes": {"recovery-data": {}},
            "services": {"mailserver": {
                "volumes": ["recovery-data:/var/lib/rmail/data"],
                "command": ["run", "--data-dir", recovered, "--local-tls", "--remote-dashboard",
                            "--https-listen", "0.0.0.0:8443", "--imaps-listen", "0.0.0.0:1993"],
            }},
        }))
        try:
            # Let Compose initialize the fresh volume with the image's non-root permissions.
            # Mount the original volume read-only for the restore command alone.
            compose("stop", "mailserver")
            source_volume = json.loads(compose("config", "--format", "json", capture=True))["volumes"]["mail-data"]["name"]
            compose("run", "--rm", "--no-deps", "--volume", source_volume + ":/mnt/source:ro",
                    "mailserver", "--data-dir", recovered, "restore", "/mnt/source/backups/smoke", override=override)
            compose("up", "-d", "--force-recreate", "--wait", "--wait-timeout", "120", override=override)
            assert read_inbox(snapshot_bodies) == original_mailbox
            api("GET", "session", 401, cookie=cookie)
            api("POST", "session", 204, admin)
        finally:
            compose("down", "--volumes", override=override)
    if export_path:
        os.replace(export_path + ".partial", export_path)
    print("Linux container: executable architecture, TLS delivery, persistence and snapshot restore passed.")
finally:
    compose("down", "--volumes", "--rmi", "local")
