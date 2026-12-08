"""Provision through HTTPS and access the resulting real mailbox over IMAPS."""
import base64
import hmac
import concurrent.futures
import contextlib
import http.client
import imaplib
import json
import os
from pathlib import Path
import re
import socketserver
import threading
import smtplib
import ssl
import sqlite3
import subprocess
import sys
import time
import unicodedata
from urllib.parse import urlencode

binary, root = sys.argv[1], Path(sys.argv[2])
ctx = ssl.create_default_context(cafile=str(root / "chain.pem"))
cmd = [binary, "run", "--data-dir", str(root / "data"), "--tls-cert", str(root / "chain.pem"),
       "--tls-key", str(root / "key.pem"), "--smtp-listen", "127.0.0.1:0", "--imaps-listen", "127.0.0.1:0"]
admin = {"login": "root", "password": "test administrator passphrase"}
user = {"login": "alice@example.org", "password": "test mailbox passphrase"}


class DeferringRelay(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.sendall(b"421 4.3.2 Retry later\r\n")

class SilentRelay(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.settimeout(45)
        self.request.recv(1)  # Hold the greeting until the probe closes the socket.


@contextlib.contextmanager
def server(remote=False, data_dir=None, daily_backup_at=None, routes=None, require_domain_proof=False):
    scope = "Remote HTTPS" if remote else "Local HTTPS"
    path = (data_dir if data_dir is not None else root) / "service.log"
    with socketserver.TCPServer(("127.0.0.1", 0), DeferringRelay) as relay:
        thread = threading.Thread(target=relay.serve_forever, daemon=True)
        thread.start()
        with path.open("wb") as log:
            server_cmd = list(cmd)
            if require_domain_proof:
                server_cmd.append("--require-verified-forwarding-domain")
            if data_dir is not None:
                server_cmd[server_cmd.index("--data-dir") + 1] = str(data_dir)
            if routes is not None:
                server_cmd.extend(["--delivery-routes", str(routes)])
            if daily_backup_at is not None:
                server_cmd.extend(["--daily-backup-at", daily_backup_at, "--backup-retention-days", "7"])
            proc = subprocess.Popen(server_cmd + (["--remote-dashboard","--local-dashboard-port","0"] if remote else []) + ["--submissions-listen", "127.0.0.1:0", "--relay-host", "127.0.0.1",
                                           "--relay-port", str(relay.server_address[1]), "--https-listen", "127.0.0.1:0"], stderr=log)
        try:
            deadline = time.monotonic() + 12
            while time.monotonic() < deadline and proc.poll() is None:
                rows = path.read_text(errors="replace").splitlines()
                ports = {}
                for row in rows:
                    match = re.search(r"127\.0\.0\.1:(\d+)", row)
                    if match:
                        for label in [scope, "IMAP", "Mail", "Submission"]:
                            if label + " listener bound" in row:
                                ports[label] = int(match[1])
                if len(ports) == 4:
                    yield ports[scope], ports["Mail"], ports["IMAP"], ports["Submission"]
                    return
                time.sleep(0.05)
            raise AssertionError(path.read_text(errors="replace"))
        finally:
            relay.shutdown()
            thread.join()
            proc.terminate()
            try:
                proc.wait(10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def api(port, method, path, status, data=None, cookie=None, headers=None, timeout=5):
    hdr = {"Content-Type": "application/octet-stream" if isinstance(data, bytes) else "application/json", "X-RMail-Request": "1"}
    if cookie:
        hdr["Cookie"] = cookie
    hdr.update(headers or {})
    conn = http.client.HTTPSConnection("localhost", port, context=ctx, timeout=timeout)
    try:
        conn.request(method, "/api/" + path, data if isinstance(data, bytes) else json.dumps(data) if data is not None else None, hdr)
        resp = conn.getresponse()
        raw = resp.read()
        assert resp.status in status, (method, path, resp.status, raw)
        assert resp.getheader("Cache-Control") == "no-store"
        return resp.status, json.loads(raw) if raw else {}, resp.getheader("Set-Cookie")
    finally:
        conn.close()


def smtp_client(port):
    return smtplib.SMTP("localhost", port, local_hostname="localhost", timeout=5)


def submission_client(port):
    return smtplib.SMTP_SSL("localhost", port, local_hostname="localhost", context=ctx, timeout=5)


@contextlib.contextmanager
def revocable_imap(port):
    client = imaplib.IMAP4_SSL("localhost", port, ssl_context=ctx, timeout=5)
    try:
        yield client
    finally:
        # Server revocation closes the socket before a client can send LOGOUT.
        client.shutdown()


@contextlib.contextmanager
def idle_notifications(client, expected):
    client.send(b"classify IDLE\r\n")
    assert client.readline().startswith(b"+")
    yield
    while True:
        line = client.readline()
        if line == expected:
            break
        assert line.startswith(b"* ") and line.endswith(b" RECENT\r\n"), (line, expected)
    client.send(b"DONE\r\n")
    while True:
        line = client.readline()
        if line.startswith(b"classify OK"):
            break
        assert line.startswith(b"* ") and line.endswith(b" RECENT\r\n"), line


def login(port, who):
    _, _, cookie = api(port, "POST", "session", [204], who)
    for flag in ["Secure", "HttpOnly", "SameSite=Strict", "Path=/"]:
        assert flag in cookie
    return cookie.split(";")[0]


def cli_status(command="status"):
    proc = subprocess.run([binary, command, "--data-dir", str(root / "data")],
                          capture_output=True, text=True, timeout=5)
    return proc.returncode, proc.stdout.strip()

def dns_report(action, *domains, expected):
    result = subprocess.run([binary, "--data-dir", str(root / "data"), "dns", action, *domains],
                            capture_output=True, text=True, timeout=30)
    assert result.returncode == expected, (result.stdout, result.stderr)
    return json.loads(result.stdout) if result.stdout.strip() else None

def dns_check(*domains, expected):
    return dns_report("check", *domains, expected=expected)

def dns_export(domain, expected):
    result = subprocess.run([binary, "--data-dir", str(root / "data"), "dns", "export", domain],
                            capture_output=True, text=True, timeout=5)
    assert result.returncode == expected, result.stderr
    if expected:
        assert not result.stdout
    return result.stdout

with socketserver.TCPServer(("127.0.0.1", 0), DeferringRelay) as relay:
    thread = threading.Thread(target=relay.serve_forever, daemon=True)
    thread.start()
    try:
        probe = subprocess.run([binary, "--data-dir", str(root / "data"), "test-relay",
                                "--relay-host", "127.0.0.1", "--relay-port", str(relay.server_address[1])],
                               capture_output=True, text=True, timeout=10)
        assert probe.returncode == 1 and "SMTP 421" in probe.stderr
        assert "Retry later" not in probe.stderr
    finally:
        relay.shutdown()
        thread.join()
dns_export("example.org", 1)
dns_check(expected=1)
assert cli_status() == (4, "Uninitialized")
assert cli_status("config") == (1, "")
assert not (root / "data").exists()
# Discover the listener via the runtime configuration even when startup info is filtered.
quiet_dir = root / "quiet-data"
route_file = root / "quiet-routes.json"
(root / "relay-pass").write_text("credential-test-value")
route_file.write_text(json.dumps([
    {"domain":"Custom.Example.", "mode":"relay", "host":"relay.example", "port":587,
     "username":"test-relay-user", "password_file":"relay-pass"},
    {"domain":"direct.example", "mode":"direct"}
]))
quiet_cmd = [binary, "--data-dir", str(quiet_dir), "--https-listen", "127.0.0.1:0",
             "--log-level", "warn", "--delivery-routes", str(route_file), "run"]
quiet = subprocess.Popen(quiet_cmd, stderr=subprocess.PIPE, stdout=subprocess.DEVNULL)
try:
    deadline = time.monotonic() + 10
    while quiet.poll() is None and time.monotonic() < deadline:
        snapshot = subprocess.run([binary, "--data-dir", str(quiet_dir), "config"],
                                  capture_output=True, timeout=5)
        if snapshot.returncode == 0:
            active = json.loads(snapshot.stdout)
            assert active["domain_delivery"] == {"custom.example":"relay", "direct.example":"direct_mx"}
            assert active["default_delivery"] == "direct_mx"
            for secret in (b"credential-test-value", b"test-relay-user", b"relay-pass"):
                assert secret not in snapshot.stdout
            assert active["log_level"] == "warn" and active["listeners"]
            break
        time.sleep(0.05)
    else:
        raise AssertionError("Filtered server failed to publish configuration")
finally:
    quiet.terminate()
    diagnostics = quiet.communicate(timeout=10)[1]
assert b"listener bound" not in diagnostics
secret_path = root / "data/keys/remote-setup.token"
with server(remote=True) as (port, smtp, imaps, submission):
    code, output = cli_status("config")
    assert code == 0
    config = json.loads(output)
    assert config["hostname"] == "localhost" and config["default_delivery"] == "relay"
    assert config["log_level"] == "info"
    endpoints = [(row["protocol"], row["address"]) for row in config["listeners"]]
    for protocol, bound in [("https", port), ("smtp_starttls", smtp), ("imaps", imaps), ("submissions", submission)]:
        assert (protocol, f"127.0.0.1:{bound}") in endpoints
    assert len(endpoints) == 5
    old_token = secret_path.read_text().strip()
    assert re.fullmatch(r"[0-9a-f]{64}", old_token)
    if sys.platform != "win32":
        assert secret_path.stat().st_mode & 0o077 == 0
    assert old_token not in (root / "service.log").read_text()

with server(remote=True, require_domain_proof=True) as (port, smtp, imaps, submission):
    setup_token = secret_path.read_text().strip()
    assert setup_token != old_token
    for token in [old_token, "0" * 64, None]:
        assert api(port, "POST", "setup", [403], dict(admin,setup_token=token))[1]["error"] == "setup_token_required"
    assert cli_status() == (0, "Running")
    assert api(port, "GET", "health", [200])[1] == {"status":"ready"}
    api(port, "GET", "statistics/runtime", [401])
    assert api(port, "GET", "setup", [200])[1] == {"setup_required":True,"default_locale":"en","setup_token_required":True}
    for tag in ["en","ko","ja","zh-CN","zh-TW"]:
        conn=http.client.HTTPSConnection("localhost",port,context=ctx,timeout=5)
        try:
            conn.request("GET",f"/locales/{tag}.json")
            resp=conn.getresponse()
            assert resp.status == 200 and json.loads(resp.read())["signIn"]
        finally:
            conn.close()
    api(port,"POST","setup",[400],dict(admin,locale="unknown",setup_token=setup_token))

    api(port, "POST", "setup", [403], admin, headers={"Origin": "https://other.test"})
    api(port, "POST", "setup", [403], admin, headers={"X-RMail-Request": ""})
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        statuses = list(pool.map(lambda _: api(port, "POST", "setup", [201, 409], dict(admin,locale="ko",setup_token=setup_token))[0], range(2)))
    assert sorted(statuses) == [201, 409]
    assert not secret_path.exists()
    assert setup_token not in (root / "service.log").read_text()
    api(port, "POST", "setup", [409], dict(admin,setup_token=setup_token))
    api(port, "POST", "domains", [401], {"name": "example.org"})
    cookie = login(port, admin)
    assert api(port,"GET","setup",[200])[1]["default_locale"]=="ko"
    api(port,"PUT","settings/language",[204],{"locale":"ja"},cookie)
    assert api(port,"GET","preferences/language",[200],cookie=cookie)[1]["locale"] is None
    api(port,"PUT","preferences/language",[204],{"locale":"zh-CN"},cookie)
    assert api(port, "GET", "session", [200], cookie=cookie)[1]["server_admin"]
    assert api(port, "GET", "absent", [404])[1]["error"] == "not_found"
    assert api(port, "PUT", "session", [405])[1]["error"] == "method_not_allowed"
    assert api(port, "POST", "domains/bad/accounts", [400], {"local":"a","password":"p"}, cookie)[1]["error"] == "invalid_domain_id"
    assert api(port, "POST", "domains", [413], {"name":"a"*9000}, cookie)[1]["error"] == "invalid_json"
    domain = api(port, "POST", "domains", [201], {"name": "example.org"}, cookie)[1]["id"]
    alice = api(port, "POST", f"domains/{domain}/accounts", [201],
        {"local": "alice", "password": user["password"]}, cookie)[1]["id"]
    uc = login(port, user)
    assert json.loads(cli_status("config")[1])["require_verified_forwarding_domain"]
    assert api(port,"GET","mail/forward-destination",[200],cookie=uc)[1]["domain_verification_required"]
    for endpoint in ["mail/forward-destination", "mail/forward-destination/active"]:
        assert api(port,"POST",endpoint,[409],{"address":"outside@remote.test"},uc)[1]["error"] == "forwarding_domain_unverified"

    api(port, "PUT", "tls/enrollment", [403], {"agree_tos": False}, uc)
    # Rejected credentials still exhaust the per-connection failure budget.
    rejected = submission_client(submission)
    try:
        assert rejected.ehlo()[0] == 250
        codes = [rejected.docmd("AUTH PLAIN", "AA==")[0] for _ in range(3)]
        assert codes == [535, 535, 421], codes
    finally:
        rejected.close()
    # The setup administrator has a dashboard identity and no mail account.
    with submission_client(submission) as client:
        try:
            client.login(admin["login"], admin["password"])
        except smtplib.SMTPAuthenticationError as error:
            assert error.smtp_code == 535
        else:
            raise AssertionError("Mailbox-free administrator authenticated to SMTP")
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx, timeout=5) as client:
        try:
            client.login(admin["login"], admin["password"])
        except imaplib.IMAP4.error as error:
            assert "AUTHENTICATIONFAILED" in str(error)
        else:
            raise AssertionError("Mailbox-free administrator authenticated to IMAP")
    admin_sessions = api(port, "GET", "preferences/sessions", [200], cookie=cookie)[1]["items"]
    assert all(s["source"] == "web" for s in admin_sessions)
    admin_attempts = api(port, "GET", "preferences/login-history", [200], cookie=cookie)[1]["items"]
    assert {h["source"] for h in admin_attempts if not h["success"]} >= {"imap", "smtp"}
    client_path = "mail/client-settings"
    api(port,"GET",client_path,[401])
    api(port,"GET",client_path,[404],cookie=cookie)
    client = api(port,"GET",client_path,[200],cookie=uc)[1]
    assert client["app_password_required"] is False
    assert client["storage"] == {"used":"0","limit":None}
    assert client["email"] == user["login"] and client["hostname"] is None
    for key,bound in [("imap",imaps),("submission",submission)]:
        [endpoint] = client[key]
        assert endpoint["port"] == bound and endpoint["implicit_tls"] and endpoint["local_host"] == "localhost"
        assert endpoint["mail_tls"]["state"] == "active" and endpoint["mail_tls"]["hostname_matches"]
        assert endpoint["mail_tls"]["validity"]["status"] == "current"
    row = client["imap"][0]
    with imaplib.IMAP4_SSL(row["hostname"], row["port"], ssl_context=ctx, timeout=5) as guided:
        assert guided.login(client["email"], user["password"])[0] == "OK"
        assert guided.noop()[0] == "OK"
    row = client["submission"][0]
    with smtplib.SMTP_SSL(row["hostname"], row["port"], context=ctx, timeout=5, local_hostname="localhost") as guided:
        assert guided.login(client["email"], user["password"])[0] == 235
    api(port, "GET", "mail/folders", [401])
    api(port, "GET", "mail/folders", [404], cookie=cookie)
    folders = api(port, "GET", "mail/folders", [200], cookie=uc)[1]
    inbox = next(f for f in folders if f["name"] == "Inbox")
    assert len(folders) == 6 and inbox["messages"] == inbox["unread"] == 0
    messages = f"mail/folders/{inbox['id']}/messages"
    api(port, "GET", messages, [403], cookie=cookie)
    api(port, "GET", messages + "?limit=101", [400], cookie=uc)
    assert api(port, "GET", messages, [200], cookie=uc)[1] == {"items": [], "next": None}
    api(port,"GET","mail/senders",[401])
    api(port,"GET","mail/senders",[404],cookie=cookie)
    assert api(port,"GET","mail/senders",[200],cookie=uc)[1]["primary"] == user["login"]
    draft_collection = "mail/drafts"
    api(port, "GET", draft_collection, [401])
    api(port, "POST", draft_collection, [404], {"markdown":"private"}, cookie)
    signature_path = "preferences/signature"
    signature = "**Support team**"
    api(port, "GET", signature_path, [401])
    api(port, "GET", signature_path, [404], cookie=cookie)
    for _ in range(2):
        api(port, "PUT", signature_path, [204], {"previous":"", "markdown":signature}, uc)
    api(port, "PUT", signature_path, [409], {"previous":"", "markdown":"stale change"}, uc)
    api(port, "PUT", signature_path, [413], {"previous":signature, "markdown":"a"*8193}, uc)
    from email import policy as email_policy
    from email.parser import BytesParser
    def download_draft(path, revision):
        conn = http.client.HTTPSConnection("localhost",port,context=ctx,timeout=5)
        try:
            conn.request("GET",f"/api/{path}?revision={revision}",headers={"Cookie":uc})
            response = conn.getresponse()
            assert response.status == 200 and response.getheader("Content-Disposition") == "attachment; filename=draft.eml"
            return response.read()
        finally:
            conn.close()

    seeded = api(port, "POST", "mail/compose", [201], cookie=uc)[1]
    assert seeded["content"]["markdown"] == "\n\n" + signature
    seeded_path = f"{draft_collection}/{seeded['id']}"
    assert api(port, "GET", seeded_path, [200], cookie=uc)[1] == seeded
    empty = BytesParser(policy=email_policy.default).parsebytes(download_draft(seeded_path + "/original", seeded["revision"]))
    assert all(empty.get(field) is None for field in ("To", "Cc", "Bcc"))
    assert empty["X-Unsent"] == "1" and "Support team" in empty.get_body(("plain",)).get_content()
    api(port, "DELETE", seeded_path, [204], {"revision":1}, uc)
    draft_body = {"to":"unfinished@", "subject":"한글 초안", "markdown":"# Note\n" + "a" * 12000}
    draft = api(port,"POST",draft_collection,[201],draft_body,uc)[1]
    draft_path = f"{draft_collection}/{draft['id']}"
    assert draft["revision"] == 1 and draft["content"]["markdown"] == draft_body["markdown"]
    update = {"revision":1, "content":dict(draft_body,markdown="**saved**")}
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        outcomes = list(pool.map(lambda _: api(port,"PUT",draft_path,[200,409],update,uc),range(2)))
    assert sorted(row[0] for row in outcomes) == [200,409]
    assert next(row[1] for row in outcomes if row[0]==409)["error"] == "draft_conflict"
    api(port,"DELETE",draft_path,[409],{"revision":1},uc)
    assert api(port,"GET",draft_collection,[200],cookie=uc)[1]["items"][0]["revision"] == 2
    # A refused upload must leave the stored draft revision available for a retry.
    before_upload = api(port, "GET", draft_path, [200], cookie=uc)[1]
    upload_path = draft_path + "/attachments?revision=2&name=oversized.bin"
    rejected = api(port, "POST", upload_path, [413], bytes(2 * 1024 * 1024 + 1), uc)[1]
    assert rejected["error"] == "size_limit"
    assert api(port, "GET", draft_path, [200], cookie=uc)[1] == before_upload
    # Keep local edits with the files visible in that tab. A later upload stays on the source.
    first_file = api(port,"POST", draft_path + "/attachments?revision=2&name=original.bin",
                     [200], b"original", uc)[1]
    keep_id = first_file["attachments"][0]["id"]
    latest = api(port,"POST", draft_path + "/attachments?revision=3&name=later.bin",
                 [200], b"later", uc)[1]
    copy_payload = {"content":dict(draft_body, markdown="local edits", bcc="blind@example.net"), "attachments":[keep_id]}
    copy_path = draft_path + "/copy"
    api(port,"POST",copy_path,[401],copy_payload)
    api(port,"POST",copy_path,[404],copy_payload,cookie)
    saved_copy = api(port,"POST",copy_path,[201],copy_payload,uc)[1]
    assert saved_copy["id"] != draft["id"] and saved_copy["content"]["markdown"] == "local edits"
    assert [(a["name"],a["bytes"]) for a in saved_copy["attachments"]] == [("original.bin",8)]
    assert saved_copy["attachments"][0]["id"] != keep_id
    assert api(port,"GET",draft_path,[200],cookie=uc)[1] == latest
    eml_path = f"{draft_collection}/{saved_copy['id']}/original"
    revision = saved_copy["revision"]
    api(port,"GET",eml_path + f"?revision={revision}",[401])
    api(port,"GET",eml_path + f"?revision={revision}",[404],cookie=cookie)
    api(port,"GET",eml_path + "?revision=1",[409],cookie=uc)
    draft_wire = download_draft(eml_path, revision)
    exported = BytesParser(policy=email_policy.default).parsebytes(draft_wire)
    assert exported["X-Unsent"] == "1" and exported["Bcc"].addresses[0].addr_spec == "blind@example.net"
    assert exported["To"].groups[0].display_name == "unfinished@" and not exported["To"].addresses
    assert exported["Subject"] == "한글 초안" and exported.get_body(("plain",)).get_content().strip() == "local edits"
    part, = exported.iter_attachments()
    assert part.get_filename() == "original.bin" and part.get_payload(decode=True) == b"original"
    with imaplib.IMAP4_SSL("localhost",imaps,ssl_context=ctx,timeout=5) as importer:
        assert importer.login(user["login"],user["password"])[0] == "OK"
        assert importer.append("Drafts",r"(\Draft)",None,draft_wire)[0] == "OK"
        assert importer.select("Drafts") == ("OK",[b"1"])
        fetched = importer.fetch("1","(FLAGS BODY.PEEK[])")[1][0]
        assert b"\\Draft" in fetched[0] and fetched[1] == draft_wire
        draft_folder = next(f["id"] for f in folders if f["name"] == "Drafts")
        uid = importer.uid("SEARCH", None, "ALL")[1][0].decode()
        edit_path = f"mail/folders/{draft_folder}/messages/{uid}/draft-copy"
        api(port,"POST",edit_path,[401])
        api(port,"POST",edit_path,[404],cookie=cookie)
        api(port,"POST",f"{messages}/{uid}/draft-copy",[403],cookie=uc)
        editable = api(port,"POST",edit_path,[201],cookie=uc)[1]
        fields = editable["content"]
        assert fields["plain_text"] and fields["to"] == "unfinished@" and fields["bcc"] == "blind@example.net", fields
        assert fields["subject"] == "한글 초안" and fields["markdown"].strip() == "local edits"
        assert [(a["name"],a["bytes"]) for a in editable["attachments"]] == [("original.bin",8)]
        edited_path = f"{draft_collection}/{editable['id']}"
        edited_eml = BytesParser(policy=email_policy.default).parsebytes(download_draft(edited_path + "/original",editable["revision"]))
        assert next(edited_eml.iter_attachments()).get_payload(decode=True) == b"original"
        api(port,"DELETE",edited_path,[204],{"revision":editable["revision"]},uc)
        assert importer.fetch("1","(BODY.PEEK[])")[1][0][1] == draft_wire
        assert importer.store("1","+FLAGS",r"(\Deleted)")[0] == "OK"
        assert importer.expunge()[0] == "OK"
    api(port,"DELETE",f"{draft_collection}/{saved_copy['id']}",[204],{"revision":saved_copy["revision"]},uc)
    latest = api(port,"DELETE",draft_path + f"/attachments/{keep_id}",[200],{"revision":4},uc)[1]
    assert api(port,"POST",copy_path,[409],copy_payload,uc)[1]["error"] == "draft_conflict"
    assert len(api(port,"GET",draft_collection,[200],cookie=uc)[1]["items"]) == 1
    # Keep the zero-usage checks below independent of this draft.
    api(port,"DELETE",draft_path,[204],{"revision":latest["revision"]},uc)
    api(port,"GET",draft_path,[404],cookie=uc)
    dns_path = f"domains/{domain}/dns"
    api(port, "POST", "system/public-addresses", [401])
    api(port, "POST", "system/public-addresses", [403], cookie=uc)
    relay_probe = f"domains/{domain}/relay-test"
    api(port, "POST", relay_probe, [401])
    api(port, "POST", relay_probe, [403], cookie=uc)
    assert api(port, "POST", relay_probe, [502], cookie=cookie)[1]["error"] == "relay_test_failed"
    events = api(port, "POST", "audit/search", [200], {"action":"relay_test_requested"}, cookie)[1]["items"]
    assert [(e["actor"], e["subject"]) for e in events] == [(admin["login"], "example.org")]
    challenge = dns_path + "/ownership"
    for endpoint in (challenge, challenge + "/verify"):
        api(port, "POST", endpoint, [401])
        api(port, "POST", endpoint, [403], cookie=uc)
    assert dns_report("ownership", "EXAMPLE.ORG.", expected=3) == {"status":"not_requested"}
    assert dns_report("ownership", "example.org", expected=3) == {"status":"not_requested"}
    dns_report("ownership", "unknown.invalid", expected=1)
    before_challenge = api(port, "GET", dns_path, [200], cookie=cookie)[1]
    assert "ownership" not in before_challenge
    gate = before_challenge["forwarding_ownership"]
    assert gate["permitted"] is False and gate["recheck"] == {"state":"unscheduled"}
    assert abs(gate["checked_at"] - time.time()) < 30
    proof = api(port, "POST", challenge, [200], cookie=cookie)[1]
    assert proof["verified_at"] is None
    assert proof["record"]["fqdn"] == "_rmail-verify.example.org."
    assert re.fullmatch("rmail-verification=[0-9a-f]{32}", proof["record"]["value"])
    inspected = dns_report("ownership", "EXAMPLE.ORG.", expected=3)
    assert inspected["record"] == proof["record"] and inspected["verified_at"] is None
    assert inspected["status"] in {"invalid", "missing", "unreachable"}
    assert api(port, "POST", challenge, [200], cookie=cookie)[1] == proof

    assert dns_check(expected=3) == [{"domain": "example.org", "active": True, "configured": False, "records": []}]
    assert dns_check("--reverse", expected=3)[0]["reverse"] == []
    dns_check("unknown.invalid", expected=1)
    dns_export("example.org", 1)
    dns_export("unknown.invalid", 1)
    assert api(port, "GET", dns_path, [200], cookie=cookie)[1]["settings"] is None
    published_spf = api(port, "POST", dns_path + "/spf", [200], {"direct_senders": []}, cookie)[1]
    assert published_spf["owner"] == "example.org." and published_spf["suggestion"] is None
    api(port, "POST", dns_path + "/spf", [400], {"direct_senders": ["1.1.1.1"]}, cookie)
    for inspection in (dns_check("--mx", expected=3)[0]["mx"],
                       api(port, "POST", dns_path + "/mx", [200], cookie=cookie)[1]):
        assert inspection["state"] in {"published", "missing", "unreachable"}
        if inspection["state"] == "published":
            assert inspection["records"] and inspection["records"] == sorted(inspection["records"])
            assert all(0 <= priority <= 65535 and host.endswith(".") for priority, host in inspection["records"])
    api(port, "POST", dns_path + "/mx", [401])
    api(port, "POST", dns_path + "/mx", [403], cookie=uc)
    api(port, "POST", dns_path + "/dmarc", [401])
    api(port, "POST", dns_path + "/dmarc", [403], cookie=uc)
    zone_endpoint = dns_path + "/zone"
    expected_policy = {"dmarc":"v=DMARC1; p=none"}
    api(port,"POST",zone_endpoint,[401],expected_policy)
    api(port,"POST",zone_endpoint,[403],expected_policy,uc)
    api(port,"POST",zone_endpoint,[404],expected_policy,cookie)
    api(port,"POST",zone_endpoint,[400],{},cookie)
    for operation in ["/verify", "/reverse"]:
        api(port, "POST", dns_path + operation, [404], cookie=cookie)
        api(port, "POST", dns_path + operation, [403], cookie=uc)
        api(port, "POST", dns_path + operation, [401])
    api(port, "PUT", dns_path, [200], {"hostname": "mail.example.org", "ipv6": "2606:4700::1"}, cookie)
    assert api(port, "POST", dns_path + "/reverse", [200], cookie=cookie)[1] == []
    assert api(port,"POST",zone_endpoint,[409],{"spf":"v=spf1 ip4:8.8.8.8 -all"},cookie)[1]["error"] == "zone_policy_changed"
    v6_plan = api(port, "PUT", dns_path, [200], {
        "hostname": "mail.example.org", "ipv6": "2606:4700::1", "ipv6_confirmed": True
    }, cookie)[1]
    assert [r["kind"] for r in v6_plan["records"]] == ["AAAA", "MX", "TXT"]
    assert v6_plan["ownership"] == proof
    assert v6_plan["records"][0]["value"] == "2606:4700::1"
    assert v6_plan["records"][1]["value"] == v6_plan["records"][0]["fqdn"]
    assert v6_plan["records"][2]["value"].startswith("v=DKIM1;")
    v6_zone = dns_export("example.org", 0)
    def verify_exported_zone(plan, zone):
        if os.environ.get("RMAIL_TEST_UNBOUND"):
            subprocess.run([sys.executable, str(Path(__file__).resolve().parents[3] / "tests" / "dns_zone.py"),
                            json.dumps(plan), os.environ["RMAIL_TEST_UNBOUND"]], input=zone,
                           text=True, check=True, timeout=15)

    verify_exported_zone(v6_plan, v6_zone)
    assert "mail IN AAAA 2606:4700::1" in v6_zone and " IN A " not in v6_zone
    config = {"hostname": "Mail.Example.org.", "ipv4": "8.8.8.8"}
    api(port, "PUT", dns_path, [403], config, uc)
    plan = api(port, "PUT", dns_path, [200], config, cookie)[1]
    assert plan["client_listeners"] == {
        key: [{"port": port_number, "loopback": True, "implicit_tls": True}]
        for key, port_number in [("imap", imaps), ("submission", submission)]
    }
    assert plan["delivery_mode"] == "relay"
    records = plan["records"]
    [report] = dns_check("--policies", "--reverse", "EXAMPLE.ORG.", expected=3)
    [reverse] = report["reverse"]
    assert reverse["address"] == config["ipv4"] and reverse["hostname"] == "mail.example.org"
    assert reverse["ptr"] in {"verified", "invalid", "missing", "unreachable"}
    assert (reverse["forward_confirmation"] is not None) == (reverse["ptr"] == "verified")
    for policy, prefix in (("spf", ""), ("dmarc", "_dmarc.")):
        inspection = report["policies"][policy]
        assert inspection["state"] in {"published", "review", "parent", "duplicate", "missing", "unreachable"}
        if policy == "spf":
            assert inspection["owner"] == "example.org." and inspection["suggestion"] is None
        else:
            assert inspection["owner"].startswith(prefix)
    assert report["domain"] == "example.org" and report["configured"]
    assert [entry["record"] for entry in report["records"]] == records
    assert all(entry["status"] in {"verified", "warning", "invalid", "missing", "unreachable"}
               for entry in report["records"])
    mail_tls = plan["mail_tls"]
    assert mail_tls["state"] == "active" and mail_tls["hostname_matches"] is False
    assert mail_tls["validity"]["expires_at"] == ssl.cert_time_to_seconds("Jan  1 00:00:00 2090 GMT")
    assert api(port,"GET",client_path,[200],cookie=uc)[1]["hostname"] == "mail.example.org"
    assert len(records) == 3
    public = records[2]
    assert public["kind"] == "TXT" and public["fqdn"].endswith("._domainkey.example.org.")
    import base64
    prefix = "v=DKIM1; k=ed25519; p="
    saved_zone = dns_export("EXAMPLE.ORG.", 0)
    verify_exported_zone(plan, saved_zone)
    assert saved_zone.splitlines() == [
        "$ORIGIN example.org.", "$TTL 3600", "mail IN A 8.8.8.8",
        "@ IN MX 10 mail.example.org.", f'{public["relative_name"]} IN TXT "{public["value"]}"',
        f'_rmail-verify IN TXT "{proof["record"]["value"]}"']
    assert public["value"].startswith(prefix)
    assert len(base64.b64decode(public["value"][len(prefix):], validate=True)) == 32
    assert [(r["kind"], r["relative_name"], r["value"]) for r in records[:2]] == [
        ("A", "mail", "8.8.8.8"), ("MX", "@", "mail.example.org.")]
    api(port, "POST", dns_path + "/spf", [401], {"direct_senders": []})
    api(port, "POST", dns_path + "/spf", [403], {"direct_senders": []}, uc)
    api(port, "POST", dns_path + "/spf", [400], {"direct_senders": ["1.1.1.1"]}, cookie)
    api(port, "POST", dns_path + "/spf", [400], {"direct_senders": [config["ipv4"]]}, cookie)
    for change, code in [
        ({"ipv4": "300.1.1.1"}, "invalid_public_ipv4"),
        ({"ipv6": "8.8.8.8"}, "invalid_public_ipv6"),
        ({"ipv4": "192.168.1.1"}, "invalid_public_ipv4"),
        ({"ipv6": "3ffe::1", "ipv6_confirmed": True}, "invalid_public_ipv6"),
        ({"ipv6_confirmed": True}, "missing_confirmed_ipv6"),
        ({"hostname": "localhost"}, "invalid_mail_hostname"),
    ]:
        assert api(port, "PUT", dns_path, [400], dict(config, **change), cookie)[1]["error"] == code
    assert api(port, "GET", dns_path, [200], cookie=cookie)[1]["records"] == records
    assert api(port,"GET","preferences/language",[200],cookie=uc)[1]["locale"] is None
    api(port,"PUT","settings/language",[403],{"locale":"ko"},uc)
    api(port,"PUT","preferences/language",[204],{"locale":"ko"},uc)
    api(port,"DELETE","preferences/language",[204],cookie=uc)
    assert api(port,"GET","preferences/language",[200],cookie=uc)[1]["locale"] is None

    api(port, "POST", "domains", [403], {"name": "second.test"}, uc)
    api(port, "POST", f"domains/{domain}/accounts", [403], {"local":"other","password":"test"}, uc)
    second = api(port, "POST", "domains", [201], {"name": "example.net", "quota": 4096}, cookie)[1]["id"]
    [key] = (root / "data/keys").glob("dkim-*.pk8")
    withheld = key.with_suffix(".withheld")
    key.rename(withheld)
    try:
        assert dns_check(expected=1) == [
            {"domain": "example.net", "active": True, "configured": False, "records": []},
            {"domain": "example.org", "error": "dns_configuration_unavailable"},
        ]
        dns_export("example.org", 1)
    finally:
        withheld.rename(key)
    api(port, "GET", "domains", [403], cookie=uc)
    api(port, "GET", f"domains/{second}/accounts", [403], cookie=uc)
    first_page = api(port, "GET", "domains?limit=1", [200], cookie=cookie)[1]
    assert first_page["items"][0]["mail_hostname"] == "mail.example.org"
    assert first_page["next"] == domain and first_page["items"][0]["account_count"] == 1
    last_page = api(port, "GET", f"domains?limit=1&after={domain}", [200], cookie=cookie)[1]
    assert last_page["items"][0]["mail_hostname"] is None
    assert last_page["next"] is None and last_page["items"][0]["quota"] == 4096
    api(port, "GET", "domains?limit=201", [400], cookie=cookie)
    api(port, "GET", "domains?after=-1", [400], cookie=cookie)
    api(port, "GET", "domains/999999/accounts", [404], cookie=cookie)
    traffic = f"domains/{second}/traffic"
    api(port, "GET", traffic, [401])
    api(port, "GET", traffic, [403], cookie=uc)
    api(port, "GET", "domains/999999/traffic", [404], cookie=cookie)
    grant = f"domains/{second}/administrators/{alice}"
    api(port, "PUT", grant, [403], cookie=uc)
    admins = f"domains/{second}/administrators"
    api(port, "POST", admins, [403], {"address":user["login"]}, uc)
    api(port, "POST", admins, [404], {"address":"absent@example.org"}, cookie)
    api(port, "POST", admins, [400], {"address":"invalid"}, cookie)
    api(port, "POST", admins, [204], {"address":user["login"].upper()}, cookie)
    assert api(port, "GET", "session", [200], cookie=uc)[1]["domain_admin"]
    for _ in range(2):
        api(port, "PUT", grant, [204], cookie=cookie)
    assert api(port, "GET", admins, [200], cookie=cookie)[1]["items"] == [{"id":alice,"address":user["login"]}]
    api(port, "GET", admins, [403], cookie=uc)
    assert api(port, "GET", "session", [200], cookie=uc)[1] == {"server_admin":False,"domain_admin":True}
    api(port, "POST", f"domains/{second}/relay-test", [403], cookie=uc)
    usage = f"domains/{second}/forwarding-usage"
    api(port, "GET", usage, [401])
    api(port, "GET", f"domains/{domain}/forwarding-usage", [403], cookie=uc)
    months = api(port, "GET", usage, [200], cookie=uc)[1]
    assert len(months) == 1 and months[0]["deliveries"] == 0 and months[0]["complete"] is False
    assert api(port, "GET", traffic, [200], cookie=uc)[1][-1]["received"] == 0
    api(port, "GET", f"domains/{domain}/traffic", [403], cookie=uc)
    scoped_domains = api(port, "GET", "domains", [200], cookie=uc)[1]["items"]
    assert [(r["id"], r["mail_hostname"]) for r in scoped_domains] == [(second, None)]
    # Generate real queue entries through authenticated implicit-TLS submission.
    api(port, "GET", "statistics", [401])
    api(port, "GET", "statistics/runtime", [403], cookie=uc)
    api(port, "GET", "statistics/overview", [401])
    api(port, "GET", "statistics/overview", [403], cookie=uc)
    api(port, "POST", "audit/search", [401], {})
    api(port, "POST", "audit/search", [403], {}, uc)
    api(port, "GET", "audit/export", [401])
    api(port, "GET", "audit/export", [403], cookie=uc)
    api(port, "POST", "audit/search?limit=201", [400], {}, cookie)
    api(port, "POST", "audit/search", [400], {"query":"a"*513}, cookie)
    assert api(port, "POST", "audit/search", [200], {"query":"%"}, cookie)[1]["items"] == []
    def runtime():
        return api(port, "GET", "statistics/runtime", [200], cookie=cookie)[1]
    idle = runtime()
    assert idle["smtp_connections"] == idle["imap_connections"] == 0
    assert idle["version"] and idle["uptime_seconds"] >= 0
    with smtp_client(smtp), submission_client(submission), imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx, timeout=5):
        active = runtime()
        assert active["smtp_connections"] == 2 and active["imap_connections"] == 1
        assert active["uptime_seconds"] >= idle["uptime_seconds"]
    deadline = time.monotonic() + 3
    while True:
        counts = runtime()
        if counts["smtp_connections"] == counts["imap_connections"] == 0:
            break
        assert time.monotonic() < deadline, counts
        time.sleep(0.02)
    api(port, "GET", "statistics", [403], cookie=uc)
    stats = api(port, "GET", "statistics", [200], cookie=cookie)[1]
    assert (stats["domains"], stats["accounts"], stats["mailbox_bytes"]) == (2, 1, 0)
    assert stats["queue"] == dict.fromkeys(["pending", "sending", "delivered", "failed", "cancelled"], 0)
    policy = {"initial_minutes": 7, "maximum_minutes": 35, "lifetime_days": 3}
    api(port, "GET", "queue/policy", [401])
    api(port, "PUT", "queue/policy", [403], policy, cookie=uc)
    api(port, "GET", "queue/policy", [403], cookie=uc)
    assert api(port, "GET", "queue/policy", [200], cookie=cookie)[1]["initial_minutes"] == 30
    api(port, "PUT", "queue/policy", [204], policy, cookie=cookie)
    for key, value in [("initial_minutes", 0), ("maximum_minutes", 6), ("lifetime_days", 31)]:
        api(port, "PUT", "queue/policy", [400], {**policy, key: value}, cookie=cookie)
    assert api(port, "GET", "queue/policy", [200], cookie=cookie)[1] == policy
    api(port, "PUT", "queue/policy", [204], policy, cookie=cookie)
    events = api(port, "POST", "audit/search", [200], {"action":"queue_policy_changed","query":""}, cookie)[1]["items"]
    assert len(events) == 1 and "initial=7 min" in events[0]["subject"]
    api(port, "GET", "queue", [401])
    api(port, "GET", "queue", [403], cookie=uc)
    api(port, "GET", "queue?limit=201", [400], cookie=cookie)
    assert api(port, "GET", "queue", [200], cookie=cookie)[1] == {"items": [], "next": None}
    recipients = ["one@outside.test", "two@outside.test"]
    account_quota = f"accounts/{alice}/quota"
    domain_quota = f"domains/{domain}/quota"
    with submission_client(submission) as client:
        assert client.ehlo()[0] == 250 and client.has_extn("pipelining")
        # The initial response shares the SMTP command limit. The challenge
        # response has its own larger buffer.
        assert client.docmd("AUTH PLAIN", "A" * 504)[0] == 500
        for response in ("*", "*", "*", "!" * 12286):
            assert client.docmd("AUTH PLAIN")[0] == 334
            assert client.docmd(response)[0] == 501
        client.send(b"MAIL FROM:<alice@example.org>\r\nRCPT TO:<one@outside.test>\r\nDATA\r\n")
        assert [client.getreply()[0] for _ in range(3)] == [530, 503, 503]
        client.login(user["login"], user["password"])
        client.send(b"MAIL FROM:<alice@example.org>\r\nRCPT TO:<one@outside.test>\r\nRSET\r\nNOOP\r\n")
        assert [client.getreply()[0] for _ in range(4)] == [250, 250, 250, 250]
        for greet in (client.helo, client.ehlo):
            assert client.mail(user["login"])[0] == 250
            assert client.rcpt("discarded@outside.test")[0] == 250
            assert greet("client.example")[0] == 250
            assert client.rcpt("discarded@outside.test")[0] == 503
            assert client.mail("unowned@example.org")[0] == 553
            assert client.mail(user["login"])[0] == 250
            assert client.docmd("DATA")[0] == 503
            assert client.rset()[0] == 250
        assert not client.has_extn("auth")
        looped = "Received: from mail.example.net\r\n" * 101 + "From: alice@example.org\r\n\r\nLooped\r\n"
        try:
            client.sendmail(user["login"], recipients, looped)
        except smtplib.SMTPDataError as exc:
            assert exc.smtp_code == 554 and exc.smtp_error.startswith(b"5.4.6")
        else:
            raise AssertionError("Accepted submission exceeding the hop limit")
        assert api(port, "GET", "queue", [200], cookie=cookie)[1]["items"] == []
        for path in [account_quota, domain_quota]:
            api(port, "PUT", path, [204], {"daily_limit":1}, cookie)
            try:
                client.sendmail(user["login"], recipients, "From: alice@example.org\r\n\r\nOver limit\r\n")
            except smtplib.SMTPDataError as exc:
                assert exc.smtp_code == 452 and b"sending limit" in exc.smtp_error
            else:
                raise AssertionError("Accepted submission over recipient limit")
            assert api(port, "GET", "queue", [200], cookie=cookie)[1]["items"] == []
            api(port, "PUT", path, [204], {"daily_limit":2}, cookie)
        assert not client.sendmail(user["login"], recipients, "From: alice@example.org\r\nSubject: Test\r\n\r\nQueue test\r\n")
    first = api(port, "GET", "queue?limit=1", [200], cookie=cookie)[1]
    entry = first["items"][0]
    assert first["next"] == entry["id"]
    assert entry["sender"] == user["login"] and entry["recipient"] in recipients
    second_page = api(port, "GET", f"queue?limit=1&after={entry['id']}", [200], cookie=cookie)[1]
    assert second_page["next"] is None and second_page["items"][0]["recipient"] != entry["recipient"]
    entry_path = f"queue/{entry['id']}"
    for operation in ["retry", "cancel"]:
        api(port, "POST", f"{entry_path}/{operation}", [403], cookie=uc)
        api(port, "POST", f"queue/0/{operation}", [400], cookie=cookie)
    def wait_for_deferred(attempts):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            row = api(port, "GET", "queue?limit=1", [200], cookie=cookie)[1]["items"][0]
            if row["attempts"] >= attempts and row["state"] == "pending":
                return row
            time.sleep(0.05)
        raise AssertionError(row)
    alice_preview_path = f"accounts/{alice}/deletion-preview"
    assert api(port, "GET", alice_preview_path, [200], cookie=cookie)[1]["outstanding_deliveries"] == 2
    assert api(port, "DELETE", f"accounts/{alice}", [409], {"address": user["login"]}, cookie)[1]["error"] == "outstanding_deliveries"
    assert api(port, "DELETE", f"domains/{domain}", [409], {"name": "example.org"}, cookie)[1]["error"] == "outstanding_deliveries"
    deferred = wait_for_deferred(1)
    assert deferred["last_code"] == 421
    api(port, "POST", entry_path + "/retry", [204], cookie=cookie)
    wait_for_deferred(deferred["attempts"] + 1)
    api(port, "POST", entry_path + "/cancel", [204], cookie=cookie)
    assert api(port, "GET", alice_preview_path, [200], cookie=cookie)[1]["outstanding_deliveries"] == 1
    api(port, "GET", "queue?state=pending", [403], cookie=uc)
    api(port, "GET", "queue?state=unknown", [400], cookie=cookie)
    recipient_query = urlencode({"recipient": entry["recipient"]})
    api(port, "GET", "queue?" + recipient_query, [403], cookie=uc)
    api(port, "GET", "queue?recipient=incomplete", [400], cookie=cookie)
    matches = api(port, "GET", "queue?state=cancelled&" + recipient_query, [200], cookie=cookie)[1]
    assert [r["id"] for r in matches["items"]] == [entry["id"]] and matches["next"] is None
    assert not api(port, "GET", "queue?state=pending&" + recipient_query, [200], cookie=cookie)[1]["items"]
    cancelled = api(port, "GET", "queue?state=cancelled", [200], cookie=cookie)[1]
    assert [row["id"] for row in cancelled["items"]] == [entry["id"]] and cancelled["next"] is None
    assert not api(port, "GET", "queue?state=failed", [200], cookie=cookie)[1]["items"]
    api(port, "POST", entry_path + "/cancel", [404], cookie=cookie)
    for action in ["delivery_retry_requested", "delivery_cancelled"]:
        events = api(port, "POST", "audit/search", [200], {"action":action}, cookie)[1]["items"]
        assert [(e["actor"], e["subject"]) for e in events] == [(admin["login"], str(entry["id"]))]
    api(port, "GET", f"domains/{domain}/accounts", [403], cookie=uc)
    bob = api(port, "POST", f"domains/{second}/accounts", [201], {"local":"bob","password":"mailbox test passphrase"}, uc)[1]["id"]
    aliases = f"domains/{domain}/aliases"
    delegated = f"domains/{second}/aliases"
    api(port, "GET", aliases, [401])
    api(port, "GET", aliases, [403], cookie=uc)
    api(port, "POST", aliases, [403], {"local":"staff", "account":alice}, uc)
    api(port, "POST", delegated, [403], {"local":"staff", "account":alice}, uc)
    api(port, "POST", delegated, [403], {"local":"staff", "account":999999}, uc)
    api(port, "POST", delegated, [201], {"local":"staff", "account":bob}, uc)
    assert api(port, "GET", delegated, [200], cookie=uc)[1]["items"][0]["target"] == "bob@example.net"
    api(port, "DELETE", delegated + "/STAFF", [204], cookie=uc)
    api(port, "POST", aliases, [409], {"local":"ALICE", "account":alice}, cookie)
    api(port, "POST", aliases, [201], {"local":"Help+Desk", "account":alice}, cookie)
    api(port, "POST", aliases, [409], {"local":"help+desk", "account":alice}, cookie)
    api(port, "POST", aliases, [201], {"local":"support", "account":alice}, cookie)
    api(port, "DELETE", aliases + "/alice", [404], cookie=cookie)
    api(port, "DELETE", aliases + "/support", [403], cookie=uc)
    catch_all = f"domains/{domain}/catch-all"
    delegated_catch_all = f"domains/{second}/catch-all"
    assert api(port, "GET", catch_all, [200], cookie=cookie)[1] == {"account": None}
    api(port, "GET", catch_all, [403], cookie=uc)
    api(port, "PUT", delegated_catch_all, [403], {"account":alice}, uc)
    api(port, "PUT", delegated_catch_all, [204], {"account":bob}, uc)
    api(port, "DELETE", delegated_catch_all, [204], cookie=uc)
    api(port, "PUT", catch_all, [204], {"account":alice}, cookie)
    alias_page = api(port, "GET", aliases + "?limit=1", [200], cookie=cookie)[1]
    assert alias_page == {"items":[{"local":"help+desk", "address":"help+desk@example.org",
                                    "account":alice, "target":user["login"]}], "next":"help+desk"}
    last = api(port, "GET", aliases + "?limit=1&after=help%2Bdesk", [200], cookie=cookie)[1]
    assert last["next"] is None and last["items"][0]["local"] == "support"
    rows = api(port, "GET", f"domains/{second}/accounts", [200], cookie=uc)[1]["items"]
    assert rows == [{"id":bob, "address":"bob@example.net", "quota":0, "daily_limit":0, "sent_today":0, "used":0, "active":True, "can_reset_password":True}]
    api(port, "PUT", f"accounts/{alice}/quota", [403], {"quota":1}, uc)
    api(port, "PUT", f"domains/{second}/quota", [403], {"quota":1}, uc)
    assert api(port,"GET",f"domains/{second}/quota",[200],cookie=uc)[1]["quota"]=="4096"
    api(port,"GET",f"accounts/{alice}/quota",[403],cookie=uc)
    api(port,"GET",f"domains/{domain}/quota",[403],cookie=uc)
    preview_path = f"accounts/{bob}/deletion-preview"
    api(port, "GET", preview_path, [401])
    api(port, "GET", f"accounts/{alice}/deletion-preview", [403], cookie=uc)
    preview = api(port, "GET", preview_path, [200], cookie=uc)[1]
    assert preview == api(port, "GET", preview_path, [200], cookie=cookie)[1]
    assert preview["address"] == "bob@example.net" and preview["folders"] >= 6
    assert preview["drafts"] == 0 and preview["outstanding_deliveries"] == 0
    assert preview["messages"] == 0
    assert preview["aliases"] == 0 and preview["catch_all"] is False
    alice_preview = api(port, "GET", f"accounts/{alice}/deletion-preview", [200], cookie=cookie)[1]
    assert alice_preview["aliases"] == 2 and alice_preview["catch_all"] is True
    api(port,"GET",f"accounts/{bob}/quota",[401])
    disposable_account = {"local": "retired", "password": "disposable mailbox secret"}
    create_path = f"domains/{second}/accounts"
    retired_id = api(port, "POST", create_path, [201], disposable_account, uc)[1]["id"]
    retired_address = "retired@example.net"
    retired_session = login(port, {"login": retired_address, "password": disposable_account["password"]})
    retired_path = f"accounts/{retired_id}"
    assert api(port, "DELETE", retired_path, [409], {"address": "different@example.net"}, uc)[1]["error"] == "deletion_confirmation"
    api(port, "GET", "session", [200], cookie=retired_session)
    api(port, "DELETE", retired_path, [204], {"address": retired_address}, uc)
    api(port, "GET", "session", [401], cookie=retired_session)
    replacement_id = api(port, "POST", create_path, [201], disposable_account, uc)[1]["id"]
    assert replacement_id > retired_id
    api(port, "DELETE", f"accounts/{replacement_id}", [204], {"address": retired_address}, uc)
    retired_domain = api(port, "POST", "domains", [201], {"name": "retired.example"}, cookie)[1]["id"]
    retired_domain_path = f"domains/{retired_domain}"
    api(port, "DELETE", retired_domain_path, [401], {"name": "retired.example"})
    api(port, "DELETE", retired_domain_path, [403], {"name": "retired.example"}, uc)
    api(port, "DELETE", retired_domain_path, [409], {"name": "other.example"}, cookie)
    def deletion_confirmation():
        domains = api(port, "GET", "domains", [200], cookie=cookie)[1]["items"]
        selected = next(row for row in domains if row["id"] == retired_domain)
        return {"name": selected["name"], "membership": selected["membership"]}
    empty = deletion_confirmation()
    first_id = api(port, "POST", retired_domain_path + "/accounts", [201], disposable_account, cookie)[1]["id"]
    first = deletion_confirmation()
    assert api(port, "DELETE", retired_domain_path, [409], empty, cookie)[1]["error"] == "domain_accounts_changed"
    api(port, "DELETE", f"accounts/{first_id}", [204], {"address":"retired@retired.example"}, cookie)
    api(port, "POST", retired_domain_path + "/accounts", [201], disposable_account, cookie)
    assert api(port, "DELETE", retired_domain_path, [409], first, cookie)[1]["error"] == "domain_accounts_changed"
    api(port, "DELETE", retired_domain_path, [204], deletion_confirmation(), cookie)
    api(port, "DELETE", retired_domain_path, [404], {"name": "retired.example"}, cookie)
    maximum = str(2**63-1)
    api(port,"PUT",f"accounts/{bob}/quota",[204],{"quota":maximum},uc)
    assert api(port,"GET",f"accounts/{bob}/quota",[200],cookie=uc)[1]["quota"] == maximum
    api(port,"PUT",f"accounts/{bob}/quota",[400],{"quota":str(2**63)},uc)
    api(port, "PUT", f"accounts/{bob}/quota", [204], {"quota":4096}, uc)
    api(port, "PUT", f"accounts/{bob}/quota", [400], {"quota":-1}, uc)
    assert api(port, "GET", f"domains/{second}/accounts", [200], cookie=uc)[1]["items"][0]["quota"] == 4096
    bob_session = login(port, {"login":"bob@example.net","password":"mailbox test passphrase"})
    reset = f"accounts/{bob}/password"
    reset_data = {"new_password":"temporary recovery passphrase"}
    api(port, "PUT", reset, [401], reset_data)
    api(port, "PUT", reset, [403], reset_data, bob_session)
    api(port, "PUT", f"accounts/{alice}/password", [403], reset_data, uc)
    api(port, "PUT", reset, [400], {"new_password":""}, uc)
    draft = api(port, "POST", draft_collection, [201], {"subject":"Keep after reset","markdown":"Saved"}, bob_session)[1]
    temporary_grant = f"domains/{domain}/administrators/{bob}"
    api(port, "PUT", temporary_grant, [204], cookie=cookie)
    assert not api(port, "GET", f"domains/{second}/accounts", [200], cookie=uc)[1]["items"][0]["can_reset_password"]
    assert api(port, "GET", f"domains/{second}/accounts", [200], cookie=cookie)[1]["items"][0]["can_reset_password"]
    api(port, "PUT", reset, [403], reset_data, uc)
    api(port, "PUT", reset, [204], reset_data, cookie)
    api(port, "GET", "session", [401], cookie=bob_session)
    api(port, "POST", "session", [401], {"login":"bob@example.net","password":"mailbox test passphrase"})
    recovered_bob = login(port, {"login":"bob@example.net","password":reset_data["new_password"]})
    saved_draft = f"{draft_collection}/{draft['id']}"
    assert api(port, "GET", saved_draft, [200], cookie=recovered_bob)[1]["content"]["subject"] == "Keep after reset"
    api(port, "DELETE", saved_draft, [204], {"revision":draft["revision"]}, recovered_bob)
    api(port, "DELETE", temporary_grant, [204], cookie=cookie)
    api(port, "PUT", reset, [204], {"new_password":"mailbox test passphrase"}, uc)
    api(port, "GET", "session", [401], cookie=recovered_bob)
    bob_session = login(port, {"login":"bob@example.net","password":"mailbox test passphrase"})
    assert api(port, "GET", signature_path, [200], cookie=bob_session)[1]["markdown"] == ""
    assert api(port, "GET", signature_path, [200], cookie=uc)[1]["markdown"] == signature
    api(port, "PUT", signature_path, [204], {"previous":signature, "markdown":""}, uc)
    private = api(port,"POST",draft_collection,[201],{"bcc":"test@example.net","markdown":"Private","plain_text":True},uc)[1]
    private_path = f"{draft_collection}/{private['id']}"
    for other in [bob_session,cookie]:
        api(port,"GET",private_path,[404],cookie=other)
        api(port,"PUT",private_path,[404],{"revision":1,"content":{"subject":"other"}},other)
        api(port,"DELETE",private_path,[404],{"revision":1},other)
    archive = api(port, "POST", "mail/folders", [201], {"name":"Projects/2026"}, uc)[1]["id"]
    api(port, "POST", "mail/folders", [409], {"name":"Projects/2026"}, uc)
    api(port, "POST", "mail/folders", [404], {"name":"Other"}, cookie)
    folder_path = f"mail/folders/{archive}"
    change_folder = {"previous":"Projects/2026","name":"Projects/Next"}
    api(port, "PUT", folder_path, [401], change_folder)
    api(port,"DELETE",folder_path,[401],{"name":"Projects/2026"})
    for denied in (bob_session, cookie):
        api(port,"DELETE",folder_path,[403],{"name":"Projects/2026"},denied)
        api(port, "PUT", folder_path, [403], change_folder, denied)
    api(port,"PUT",f"mail/folders/{inbox['id']}",[400],{"previous":"Inbox","name":"Renamed"},uc)
    api(port, "GET", messages, [403], cookie=bob_session)
    api(port,"POST",messages+"/search",[403],{"query":"stored"},bob_session)
    for suffix in ["/1/attachments", "/1/attachments/1"]:
        api(port,"GET",messages+suffix,[403],cookie=bob_session)
        api(port,"GET",messages+suffix,[401])
    system_rules = "system/sender-rules"
    system_rule = {"sender":"friend@policy.test", "spam":True}
    for method, data in [("GET", None), ("PUT", system_rule), ("DELETE", {"sender":system_rule["sender"]})]:
        api(port, method, system_rules, [401], data)
        for restricted in (uc, bob_session):
            api(port, method, system_rules, [403], data, restricted)
    api(port, "PUT", system_rules, [204], system_rule, cookie)
    api(port, "PUT", system_rules, [204], system_rule, cookie)
    changes = api(port, "POST", "audit/search", [200], {"action":"server_sender_spam"}, cookie)[1]["items"]
    assert [(e["actor"],e["subject"]) for e in changes] == [(admin["login"],system_rule["sender"])]
    assert api(port, "GET", system_rules, [200], cookie=cookie)[1]["items"] == [system_rule]
    bob_rules = f"domains/{second}/sender-rules"
    alice_rules = f"domains/{domain}/sender-rules"
    personal = "mail/sender-rules"
    personal_rule = {"sender":"exception@policy.test", "spam":False}
    api(port, "PUT", personal, [401], personal_rule)
    api(port, "PUT", personal, [404], personal_rule, cookie)
    api(port, "PUT", personal, [204], personal_rule, bob_session)
    assert api(port, "GET", personal, [200], cookie=uc)[1]["items"] == []
    filtered = {"sender":"Policy.Test", "spam":True}
    api(port, "PUT", bob_rules, [401], filtered)
    api(port, "PUT", bob_rules, [403], filtered, bob_session)
    api(port, "PUT", alice_rules, [403], filtered, uc)
    api(port, "GET", bob_rules, [403], cookie=bob_session)
    api(port, "PUT", bob_rules, [400], dict(filtered,sender="*.bad"), uc)
    api(port, "PUT", bob_rules, [204], filtered, uc)
    api(port, "PUT", bob_rules, [204], {"sender":"Friend@Policy.Test","spam":False},uc)
    rule_page = api(port, "GET", bob_rules+"?limit=1", [200], cookie=uc)[1]
    assert rule_page["items"] == [{"sender":"friend@policy.test","spam":False}]
    assert api(port, "GET", bob_rules+"?after="+rule_page["next"], [200], cookie=uc)[1]["items"] == [{"sender":"policy.test","spam":True}]
    bob_guide = api(port,"GET",client_path,[200],cookie=bob_session)[1]
    assert bob_guide["email"] == "bob@example.net" and bob_guide["hostname"] is None
    bob_inbox = api(port, "GET", "mail/folders", [200], cookie=bob_session)[1][0]
    api(port, "GET", f"mail/folders/{bob_inbox['id']}/messages", [403], cookie=uc)
    api(port, "POST", messages + "/1/transfer", [403], {"destination":bob_inbox["id"],"operation":"copy"}, uc)
    api(port, "PATCH", f"accounts/{alice}", [403], {"active":False}, uc)
    with revocable_imap(imaps) as idle, submission_client(submission) as submit:
        idle.login("bob@example.net", "mailbox test passphrase")
        assert idle.select("Inbox")[0] == "OK"
        idle.send(b"watched IDLE\r\n")
        assert idle.readline().startswith(b"+")
        submit.login("bob@example.net", "mailbox test passphrase")
        assert submit.mail("bob@example.net")[0] == 250
        assert submit.rcpt("bob@example.net")[0] == 250
        api(port, "PATCH", f"accounts/{bob}", [204], {"active":False}, uc)
        api(port, "GET", "session", [401], cookie=bob_session)
        assert idle.readline().startswith(b"* BYE ")
        assert idle.readline() == b""
        assert submit.docmd("DATA")[0] == 421
        assert submit.file.readline() == b""

    api(port, "PUT", reset, [204], reset_data, uc)
    api(port, "POST", "session", [401], {"login":"bob@example.net","password":reset_data["new_password"]})
    api(port, "PUT", reset, [204], {"new_password":"mailbox test passphrase"}, uc)
    audit_log = (root / "service.log").read_text()
    assert "Administrator reset mail account password" in audit_log
    assert reset_data["new_password"] not in audit_log
    api(port, "PATCH", f"accounts/{bob}", [204], {"active":True}, uc)
    api(port, "PATCH", f"domains/{second}", [403], {"active":False}, uc)
    bob_session = login(port, {"login":"bob@example.net","password":"mailbox test passphrase"})
    with revocable_imap(imaps) as expired:
        expired.login("bob@example.net", "mailbox test passphrase")
        sessions = api(port, "GET", "preferences/sessions", [200], cookie=bob_session)[1]["items"]
        [imap_id] = [row["id"] for row in sessions if row["source"] == "imap"]
        with contextlib.closing(sqlite3.connect(root / "data/database/mailserver.db")) as db, db:
            db.execute("UPDATE sessions SET expires=unixepoch()-1 WHERE id=?", (imap_id,))
        expired.send(b"expired NOOP\r\n")
        assert expired.readline().startswith(b"* BYE ")
        assert expired.readline() == b""
        api(port, "GET", "session", [200], cookie=bob_session)
    api(port, "PATCH", f"domains/{second}", [204], {"active":False}, cookie)
    api(port, "GET", "session", [401], cookie=bob_session)
    overview = api(port, "GET", "domains", [200], cookie=uc)[1]["items"][0]
    assert overview["active"] is False and overview["account_count"] == 1
    assert api(port, "GET", f"domains/{second}/dns", [200], cookie=uc)[1]["active"] is False
    assert dns_check("example.net", expected=3)[0]["active"] is False
    api(port, "DELETE", grant, [204], cookie=cookie)
    assert api(port, "GET", admins, [200], cookie=cookie)[1]["items"] == []
    api(port, "GET", f"domains/{second}/accounts", [403], cookie=uc)
    api(port, "GET", "domains", [403], cookie=uc)
    api(port, "DELETE", "session", [204], cookie=cookie)
    api(port, "GET", "session", [401], cookie=cookie)
    with smtp_client(smtp) as sender:
        assert not sender.sendmail("sender@example.net", "help+desk@example.org", "Authentication-Results: untrusted.invalid; dkim=pass\r\nFrom: Example Sender <sender@author.test>\r\nSubject: Setup test\r\n\r\nStored\r\n")

assert dns_export("example.org", 0) == saved_zone
assert dns_report("ownership", "example.org", expected=3)["record"] == proof["record"]
assert cli_status("doctor")[0] == 0
with contextlib.closing(sqlite3.connect(root / "data/database/mailserver.db")) as db:
    [original_id] = db.execute(
        "SELECT id FROM originals WHERE bytes > 0 AND sha256 IS NOT NULL ORDER BY id LIMIT 1"
    ).fetchone()
message_path = root / "data/messages" / original_id
with message_path.open("r+b") as original:
    first = original.read(1)
    original.seek(0)
    original.write(bytes([first[0] ^ 1]))
try:
    code, report = cli_status("doctor")
    assert code == 1 and "Damaged originals: 1" in report, (code, report)
finally:
    with message_path.open("r+b") as original:
        original.write(first)
assert cli_status("doctor")[0] == 0
[key] = (root / "data/keys").glob("dkim-*.pk8")
withheld = key.with_suffix(".withheld")
key.rename(withheld)
try:
    code, report = cli_status("doctor")
    assert code == 1 and "DKIM signing key unavailable or invalid for example.org" in report
    assert not key.exists()
finally:
    withheld.rename(key)
assert cli_status("doctor")[0] == 0
with server(remote=True) as (port, smtp, imaps, submission):
    assert not secret_path.exists()
    assert not api(port, "GET", "setup", [200])[1]["setup_required"]
    api(port, "POST", "setup", [409], admin)
    restored = api(port,"GET",private_path,[200],cookie=uc)[1]
    assert restored["content"]["plain_text"] is True
    assert restored["content"]["markdown"] == "Private" and restored["content"]["bcc"] == "test@example.net"
    api(port,"DELETE",private_path,[204],{"revision":1},uc)
    cookie = login(port, admin)
    assert api(port,"GET","setup",[200])[1]["default_locale"]=="ja"
    assert api(port,"GET","preferences/language",[200],cookie=cookie)[1]["locale"]=="zh-CN"
    assert api(port, "GET", "queue/policy", [200], cookie=cookie)[1] == policy
    assert api(port, "GET", "queue?limit=1", [200], cookie=cookie)[1]["items"][0]["state"] == "cancelled"
    assert api(port, "GET", catch_all, [200], cookie=cookie)[1] == {"account": alice}
    with smtp_client(smtp) as sender:
        sender.ehlo()
        assert sender.mail("sender@example.net")[0] == 250
        assert sender.rcpt("unregistered@example.org")[0] == 250
    api(port, "DELETE", catch_all, [204], cookie=cookie)
    assert len(api(port, "GET", aliases, [200], cookie=cookie)[1]["items"]) == 2
    api(port, "DELETE", aliases + "/Help%2BDesk", [204], cookie=cookie)
    with smtp_client(smtp) as sender:
        sender.ehlo()
        assert sender.mail("sender@example.net")[0] == 250
        assert sender.rcpt("help+desk@example.org")[0] == 550
        assert sender.rcpt("support@example.org")[0] == 250
        assert sender.rcpt(user["login"])[0] == 250
    accounts = api(port, "GET", f"domains/{domain}/accounts", [200], cookie=cookie)[1]["items"]
    assert accounts[0]["address"] == user["login"] and accounts[0]["used"] > 0
    domains = api(port, "GET", "domains", [200], cookie=cookie)[1]["items"]
    assert accounts[0]["daily_limit"] == domains[0]["daily_limit"] == 2
    assert accounts[0]["sent_today"] == domains[0]["sent_today"] == 2
    assert domains[0]["used"] == accounts[0]["used"]
    for path in [f"accounts/{alice}/quota", f"domains/{domain}/quota"]:
        api(port, "PUT", path, [401], {"quota":1})
        api(port, "PUT", path, [204], {"quota":"1"}, cookie)
        assert api(port,"GET",client_path,[200],cookie=uc)[1]["storage"] == {"used":str(accounts[0]["used"]), "limit":"1"}
        assert api(port,"GET",path,[200],cookie=cookie)[1] == {"quota":"1","daily_limit":"2","sent_today":"2","used":str(accounts[0]["used"])}
        with smtp_client(smtp) as sender:
            try:
                sender.sendmail("sender@example.net", user["login"], "Subject: Limit test\r\n\r\nExtra mail\r\n")
            except smtplib.SMTPDataError as exc:
                assert exc.smtp_code == 452
            else:
                raise AssertionError("SMTP accepted delivery over quota")
        unchanged = api(port, "GET", f"domains/{domain}/accounts", [200], cookie=cookie)[1]["items"][0]
        assert unchanged["used"] == accounts[0]["used"]
        api(port, "PUT", path, [204], {"quota":0}, cookie)
    stats = api(port, "GET", "statistics", [200], cookie=cookie)[1]
    assert stats["domains"] == 2 and stats["accounts"] == 2
    assert stats["mailbox_bytes"] == accounts[0]["used"]
    assert stats["queue"]["cancelled"] == 1 and sum(stats["queue"].values()) == 2
    overview = api(port, "GET", "statistics/overview", [200], cookie=cookie)[1]
    assert overview["available_disk_bytes"] is not None and overview["available_disk_bytes"] >= 0
    assert overview["acme"] is None
    initial_tls = overview["dashboard_tls"]
    assert initial_tls["status"] == "current"
    assert initial_tls["expires_at"] == ssl.cert_time_to_seconds("Jan  1 00:00:00 2090 GMT")
    cpu = overview["runtime"]["process_cpu_percent"]
    if cpu is None:
        time.sleep(1.1)
        cpu = api(port, "GET", "statistics/overview", [200], cookie=cookie)[1]["runtime"]["process_cpu_percent"]
    assert isinstance(cpu, (int, float)) and cpu >= 0, cpu
    assert overview["runtime"]["resident_memory_bytes"] > 0
    assert overview["server"] == stats
    assert overview["runtime"]["version"] and overview["runtime"]["uptime_seconds"] >= 0
    with revocable_imap(imaps) as reader:
        reader.login(user["login"], user["password"])
        assert reader.select()[1] == [b"1"]
        assert b"Stored" in reader.fetch("1", "(BODY.PEEK[])")[1][0][1]
        web = api(port, "GET", messages, [200], cookie=uc)[1]
        row = web["items"][0]
        assert web["next"] is None and row["subject"] == "Setup test"
        assert (row["from_name"], row["from_address"]) == ("Example Sender", "sender@author.test")
        detail = f"{messages}/{row['uid']}"
        api(port, "GET", detail, [403], cookie=cookie)
        preview = api(port,"GET",detail,[200],cookie=uc)[1]
        assert "Stored" in preview["text"] and preview["dkim"] == []
        assert preview["dmarc"]["domain"] == "author.test"
        assert preview["spf"]["identity"] == "mail_from" and preview["spf"]["domain"] == "example.net"
        assert api(port,"POST",messages+"/search?limit=1",[200],{"query":"stored"},uc)[1] == web
        api(port,"POST",messages+"/search",[401],{"query":"stored"})
        image_view = detail + "/image-view"
        frame_headers = {"Sec-Fetch-Site":"same-origin","Sec-Fetch-Dest":"iframe"}
        api(port,"GET",image_view,[401],headers=frame_headers)
        api(port,"GET",image_view,[403],cookie=uc)
        api(port,"GET",image_view,[403],cookie=uc,headers=dict(frame_headers, **{"Sec-Fetch-Site":"cross-site"}))
        api(port,"GET",image_view,[403],cookie=cookie,headers=frame_headers)
        original = detail + "/original"
        api(port, "GET", original, [403], cookie=cookie)
        conn = http.client.HTTPSConnection("localhost", port, context=ctx, timeout=5)
        try:
            conn.request("GET", "/api/" + original, headers={"Cookie":uc})
            response = conn.getresponse()
            assert response.status == 200 and response.getheader("Content-Disposition").startswith("attachment;")
            assert response.getheader("Content-Type") == "application/octet-stream"
            assert response.read() == reader.fetch("1", "(BODY.PEEK[])")[1][0][1]
        finally:
            conn.close()
        flag_path = f"{messages}/{row['uid']}/flags"
        api(port, "PUT", flag_path, [403], {"flag":"read","enabled":True}, cookie)
        api(port, "PUT", flag_path, [204], {"flag":"flagged","enabled":True}, uc)
        assert b"\\Flagged" in reader.fetch("1", "(FLAGS)")[1][0]
        assert reader.store("1", "+FLAGS", r"(\Seen)")[0] == "OK"
        assert api(port, "GET", messages, [200], cookie=uc)[1]["items"][0]["flags"] & 5 == 5
        assert next(f for f in api(port, "GET", "mail/folders", [200], cookie=uc)[1] if f["name"] == "Inbox")["unread"] == 0
        stamp = row["internal_date"]
        def matches(filters):
            return [m["uid"] for m in api(port,"POST",messages+"/search",[200],filters,uc)[1]["items"]]
        assert matches({"since":stamp,"before":stamp+1,"starred":True,"read":True,"query":"Stored"}) == [row["uid"]]
        for filters in [{"since":stamp+1},{"before":stamp},{"starred":False},{"read":False}]:
            assert matches(filters) == []
        api(port,"POST",messages+"/search",[400],{"since":stamp,"before":stamp},uc)
        assert reader.store("1", "-FLAGS", r"(\Flagged)")[0] == "OK"
        assert matches({"starred":True}) == [] and matches({"starred":False}) == [row["uid"]]
        assert reader.store("1", "+FLAGS", r"(\Flagged)")[0] == "OK"
        for key, imap_flag in [("answered", r"(\Answered)"), ("draft", r"(\Draft)"), ("deleted", r"(\Deleted)")]:
            assert matches({key: False}) == [row["uid"]]
            assert reader.store("1", "+FLAGS", imap_flag)[0] == "OK"
            assert matches({key: True, "starred": True, "query": "Stored"}) == [row["uid"]]
            assert matches({key: False}) == []
            assert reader.store("1", "-FLAGS", imap_flag)[0] == "OK"
            assert matches({key: True}) == []
        action = {"destination": archive, "operation": "copy"}
        mapping = api(port, "POST", f"{messages}/{row['uid']}/transfer", [200], action, uc)[1]
        archived = f"mail/folders/{archive}/messages"
        assert api(port, "GET", archived, [200], cookie=uc)[1]["items"][0]["uid"] == mapping["destination"]
        assert reader.create("Projects/2026/Notes")[0] == "OK"
        assert reader.rename("Projects/2026","Projects/Draft")[0] == "OK"
        assert api(port,"PUT",folder_path,[409],change_folder,uc)[1]["error"] == "folder_rename_conflict"
        assert api(port,"DELETE",folder_path,[409],{"name":"Projects/2026"},uc)[1]["error"] == "folder_delete_conflict"
        api(port,"DELETE",f"mail/folders/{inbox['id']}",[400],{"name":"Inbox"},uc)
        api(port,"PUT",folder_path,[204],dict(change_folder,previous="Projects/Draft"),uc)
        assert reader.select("Projects/Next/Notes")[1] == [b"0"]
        assert reader.select("Projects/Next")[1] == [b"1"]
        saved_body = reader.uid("fetch",str(mapping["destination"]),"(BODY.PEEK[])")[1][0][1]
        assert b"Stored" in saved_body
        assert reader.status("Projects/Next", "(MESSAGES SIZE UIDNEXT)")[1] == [
            f'"Projects/Next" (MESSAGES 1 SIZE {len(saved_body)} UIDNEXT {mapping["destination"] + 1})'.encode()
        ]
        assert reader.delete("Trash")[0] == "OK"
        trash_path = f"{archived}/{mapping['destination']}/trash"
        api(port, "POST", trash_path, [401])
        api(port, "POST", trash_path, [403], cookie=cookie)
        api(port, "POST", trash_path, [204], cookie=uc)
        api(port, "POST", trash_path, [404], cookie=uc)
        assert not api(port,"POST",archived+"/search",[200],{"query":"setup"},uc)[1]["items"]
        assert reader.status("Projects/Next", "(MESSAGES SIZE UIDNEXT)")[1] == [
            f'"Projects/Next" (MESSAGES 0 SIZE 0 UIDNEXT {mapping["destination"] + 1})'.encode()
        ]
        assert reader.status("Trash", "(SIZE)")[1] == [f'"Trash" (SIZE {len(saved_body)})'.encode()]
        assert reader.select("Trash")[1] == [b"1"]
        trash = next(f for f in api(port,"GET","mail/folders",[200],cookie=uc)[1] if f["name"]=="Trash")
        trashed = f"mail/folders/{trash['id']}/messages"
        uid = api(port,"GET",trashed,[200],cookie=uc)[1]["items"][0]["uid"]
        api(port, "POST", f"{trashed}/{uid}/trash", [400], cookie=uc)
        restored = api(port, "POST", f"{trashed}/{uid}/transfer", [200], {"destination":archive,"operation":"move"}, uc)[1]
        move_path = f"{archived}/{restored['destination']}/transfer"
        api(port, "POST", move_path, [200], {"destination":trash["id"],"operation":"move"}, uc)
        api(port, "POST", move_path, [404], {"destination":trash["id"],"operation":"move"}, uc)
        api(port, "DELETE", detail, [404], cookie=uc)
        existing = api(port,"GET",trashed,[200],cookie=uc)[1]["items"][0]["uid"]
        assert reader.select("Trash")[1] == [b"1"]
        assert reader.uid("store", str(existing), "+FLAGS", r"(\Deleted)")[0] == "OK"
        assert b"\\Deleted" in reader.uid("fetch",str(existing),"(FLAGS)")[1][0]
        used = api(port,"GET","statistics",[200],cookie=cookie)[1]["mailbox_bytes"]
        copied = api(port,"POST",detail+"/transfer",[200],{"destination":trash["id"],"operation":"copy"},uc)[1]
        remove = f"{trashed}/{copied['destination']}"
        api(port, "DELETE", remove, [401])
        api(port, "DELETE", remove, [403], cookie=cookie)
        api(port, "DELETE", remove, [204], cookie=uc)
        api(port, "DELETE", remove, [404], cookie=uc)
        assert used == api(port,"GET","statistics",[200],cookie=cookie)[1]["mailbox_bytes"]
        assert "Stored" in api(port,"GET",detail,[200],cookie=uc)[1]["text"]
        assert reader.select("Trash")[1] == [b"1"]
        assert b"Stored" in reader.uid("fetch",str(existing),"(BODY.PEEK[])")[1][0][1]
        assert reader.select("Projects/Next")[1] == [b"0"]
        assert reader.select("Inbox")[1] == [b"1"]
        new_password = "changed mailbox passphrase"
        change = {"current_password":user["password"], "new_password":new_password}
        first, other = login(port, user), login(port, user)
        sessions = "preferences/sessions"
        api(port, "GET", sessions, [401])
        api(port, "GET", sessions + "?limit=0", [400], cookie=first)
        disposable = login(port, user)
        def session_rows(auth):
            return api(port, "GET", sessions, [200], cookie=auth)[1]["items"]
        def current_id(auth):
            return next(row["id"] for row in session_rows(auth) if row["current"])
        with submission_client(submission) as client:
            client.login(user["login"], user["password"])
            rows = session_rows(first)
            assert {"web", "imap", "smtp"} == {row["source"] for row in rows}
            assert all(set(row) == {"id","created","expires","source","current"} for row in rows)
            assert all(row["created"] < row["expires"] for row in rows)
            assert sum(row["current"] for row in rows) == 1
            first_page = api(port, "GET", sessions + "?limit=1", [200], cookie=first)[1]
            assert first_page["next"] == rows[0]["id"]
            rest = api(port, "GET", sessions + f"?after={first_page['next']}", [200], cookie=first)[1]
            assert first_page["items"] + rest["items"] == rows
            smtp_session = next(row for row in rows if row["source"] == "smtp")
            api(port, "DELETE", sessions + "/" + str(smtp_session["id"]), [204], cookie=first)
            assert client.mail(user["login"])[0] == 421
        assert not any(row["source"] == "smtp" for row in session_rows(first))
        history = "preferences/login-history"
        api(port, "GET", history, [401])
        api(port, "POST", "session", [401], dict(user,password="mistyped"))
        attempts = api(port, "GET", history, [200], cookie=first)[1]["items"]
        assert attempts[0]["success"] is False and attempts[0]["source"] == "web"
        assert all(set(row) == {"id","occurred","source","success"} for row in attempts)
        assert {row["source"] for row in attempts if row["success"]} == {"imap","smtp","web"}
        page = api(port, "GET", history + "?limit=1", [200], cookie=first)[1]
        assert page["items"] == attempts[:1] and page["next"] == attempts[0]["id"]
        older = api(port, "GET", history + f"?after={page['next']}", [200], cookie=first)[1]
        assert older["items"] == attempts[1:]
        admin_history = api(port, "GET", history, [200], cookie=cookie)[1]["items"]
        assert not {row["id"] for row in attempts}.intersection(row["id"] for row in admin_history)
        target = sessions + "/" + str(current_id(disposable))
        api(port, "DELETE", target, [404], cookie=cookie)
        api(port, "DELETE", sessions + "/" + str(current_id(cookie)), [404], cookie=first)
        api(port, "DELETE", target, [204], cookie=first)
        api(port, "GET", "session", [401], cookie=disposable)
        api(port, "DELETE", target, [404], cookie=first)
        api(port, "PUT", "preferences/password", [401], change)
        api(port, "PUT", "preferences/password", [403], dict(change, current_password="incorrect"), first)
        api(port, "PUT", "preferences/password", [400], dict(change, new_password=""), first)
        _, _, cleared = api(port, "PUT", "preferences/password", [204], change, first)
        assert "Max-Age=0" in cleared
        for session in [first, other]:
            api(port, "GET", "session", [401], cookie=session)
        try:
            reader.fetch("1", "(BODY.PEEK[])")
        except imaplib.IMAP4.abort as error:
            assert "Session ended" in str(error)
        else:
            raise AssertionError("Revoked IMAP session remained connected")
    api(port, "POST", "session", [401], user)
    with submission_client(submission) as sender:
        try:
            sender.login(user["login"], user["password"])
        except smtplib.SMTPAuthenticationError:
            pass
        else:
            raise AssertionError("SMTP accepted obsolete credentials")
        sender.login(user["login"], new_password)
    changed_cookie = login(port, dict(user, password=new_password))
    recovery = [binary, "reset-password", "--data-dir", str(root / "data"), user["login"], "--password-stdin"]
    recovered = "local recovery passphrase"
    def reset(password, *options):
        return subprocess.run(recovery + list(options), input=password, text=True, capture_output=True, timeout=10)
    assert reset(recovered).returncode != 0

assert reset("").returncode != 0
assert reset("x" * 1025).returncode != 0
# Simulate a lost authenticator in the stopped, disposable mail store.
with contextlib.closing(sqlite3.connect(root / "data/database/mailserver.db")) as db, db:
    db.execute("INSERT INTO two_factor SELECT id,?,1 FROM principals WHERE login=?",
               ("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", user["login"]))
assert reset(recovered).returncode == 0
with contextlib.closing(sqlite3.connect(root / "data/database/mailserver.db")) as db:
    assert db.execute("SELECT count(*) FROM two_factor").fetchone() == (1,)
result = reset(recovered + "\n", "--clear-two-factor")
assert result.returncode == 0 and recovered not in result.stdout + result.stderr

with server() as (port, smtp, imaps, submission):
    api(port, "GET", "session", [401], cookie=changed_cookie)
    api(port, "POST", "session", [401], dict(user, password=new_password))
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx, timeout=5) as reader:
        reader.login(user["login"], recovered)
        assert reader.select()[1] == [b"1"]
        assert b"Stored" in reader.fetch("1", "(BODY.PEEK[])")[1][0][1]
    assert api(port, "GET", "session", [200], cookie=cookie)[1]["server_admin"]

    # Send from an authenticated web draft to a blind local recipient and read both originals by IMAP.
    uc = login(port, dict(user, password=recovered))
    api(port,"PUT",account_quota,[204],{"daily_limit":0},cookie)
    api(port,"PUT",domain_quota,[204],{"daily_limit":0},cookie)
    source = "# 안녕하세요\n\n**강조**와 [문서](https://example.org).\n\n![사진](https://example.invalid/photo.png)"
    source += "\n\n---\n\n> 앞선 답장\n>\n> > 원문\n\n3. 목록\n   - 하위 항목\n4. 다음"
    preview = api(port,"POST","mail/preview",[200],{"markdown":source},uc)[1]
    assert "<strong>강조</strong>" in preview["html"] and "**" not in preview["text"]
    saved = api(port,"POST",draft_collection,[201],{"bcc":user["login"],"subject":"한글 제목","markdown":source},uc)[1]
    send = f"{draft_collection}/{saved['id']}/send"
    api(port,"POST",send,[409],{"revision":2},uc)
    api(port,"POST",send,[404],{"revision":1},cookie)
    path = f"{draft_collection}/{saved['id']}/attachments"
    specimen = bytes(range(256)) * 257
    upload = path + "?name=specimen.bin&revision=1"
    api(port,"POST",upload,[401],b"")
    api(port,"POST",upload,[404],b"",cookie)
    assert api(port,"POST",upload,[200],specimen,uc)[1]["revision"] == 2
    api(port,"POST",upload,[409],b"",uc)
    api(port,"POST",send,[409],{"revision":1},uc)
    api(port,"POST",send,[204],{"revision":2},uc)
    api(port,"POST",send,[404],{"revision":1},uc)
    with imaplib.IMAP4_SSL("localhost",imaps,ssl_context=ctx,timeout=5) as reader:
        reader.login(user["login"],recovered)
        assert reader.select("Inbox")[1] == [b"2"]
        raw = reader.fetch("2","(BODY.PEEK[])")[1][0][1]
        msg = BytesParser(policy=email_policy.default).parsebytes(raw)
        assert msg.get_content_type()=="multipart/mixed" and msg["Subject"]=="한글 제목"
        body_part, file_part = msg.iter_parts()
        assert body_part.get_content_type() == "multipart/alternative"
        assert file_part.get_filename() == "specimen.bin" and file_part.get_payload(decode=True) == specimen
        assert msg["From"]==user["login"] and msg["Bcc"] is None and msg["X-Unsent"] is None
        assert [part.get_content_type() for part in body_part.iter_parts()]==["text/plain","text/html"]
        assert "<img" not in preview["html"] and "사진" in preview["html"]
        plain = msg.get_body(preferencelist=("plain",)).get_content().replace("\r\n","\n")
        assert plain.strip() == preview["text"].strip()
        assert "---\n> 앞선 답장\n>> 원문\n3. 목록\n  - 하위 항목\n4. 다음" in plain
        delivered = msg.get_body(preferencelist=("html",)).get_content()
        assert delivered.count("<blockquote>") == 2 and "<hr" in delivered and "<ul>" in delivered
        assert '<strong>강조</strong>' in delivered and 'src="https://example.invalid/photo.png"' in delivered
        reader.select("Sent")
        assert raw==reader.fetch("1","(BODY.PEEK[])")[1][0][1]

    saved = api(port, "POST", draft_collection, [201], {"to":user["login"], "markdown":source, "plain_text":True}, uc)[1]
    api(port, "POST", f"{draft_collection}/{saved['id']}/send", [204], {"revision":1}, uc)
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx, timeout=5) as reader:
        reader.login(user["login"], recovered)
        assert reader.select("Inbox")[1] == [b"3"]
        raw = reader.fetch("3", "(BODY.PEEK[])")[1][0][1]
        msg = BytesParser(policy=email_policy.default).parsebytes(raw)
        assert msg.get_content_type() == "text/plain"
        assert msg.get_content().replace("\r\n","\n").rstrip("\n") == source
    # A sent copy continues the conversation with the original visible recipients.
    sent_id = next(f["id"] for f in folders if f["name"] == "Sent")
    sent_messages = f"mail/folders/{sent_id}/messages"
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx, timeout=5) as reader:
        reader.login(user["login"], recovered)
        wire = (b"From: Support <support@example.org>\r\nReply-To: alice@example.org\r\n"
                b"To: One <one@example.net>, two@example.net\r\n"
                b"Cc: one@example.net, cc@example.net, support@example.org\r\n"
                b"Bcc: hidden@example.net\r\nMessage-ID: <outgoing@example.org>\r\n"
                b"Subject: Sent copy\r\n\r\nBody\r\n")
        assert reader.append("Sent", None, None, wire)[0] == "OK"
        uid = api(port,"GET",sent_messages,[200],cookie=uc)[1]["items"][0]["uid"]
        for all_recipients in (False, True):
            draft = api(port,"POST",f"{sent_messages}/{uid}/reply",[201],{"all":all_recipients},uc)[1]
            content = draft["content"]
            assert content["from"] == "support@example.org"
            assert content["to"] == "one@example.net, two@example.net"
            assert content["cc"] == ("cc@example.net" if all_recipients else "")
            assert content["bcc"] == "" and content["references"] == ["outgoing@example.org"]
            api(port,"DELETE",f"{draft_collection}/{draft['id']}",[204],{"revision":draft["revision"]},uc)
        reader.select("Sent")
        assert reader.uid("STORE",str(uid),"+FLAGS",r"(\Deleted)")[0] == "OK"
        reader.expunge()
    # A reply keeps the conversation even if the original moves before submission.
    parent = (f"From: Sender <sender@example.net>\r\nReply-To: {user['login']}\r\n"
              f"To: Support@EXAMPLE.ORG, {user['login']}, team@example.net\r\nCc: SUPPORT@example.org, team@example.net, cc@example.net\r\n"
              "Bcc: blind@example.net\r\nSubject: Re: Thread\r\nMessage-ID: <parent@example.org>\r\n"
              "References: <ancestor@example.org>\r\n\r\nOriginal body\r\n").encode()
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx, timeout=5) as reader:
        reader.login(user["login"], recovered)
        assert reader.append("Inbox", None, None, parent)[0] == "OK"
        uid = api(port,"GET",messages,[200],cookie=uc)[1]["items"][0]["uid"]
        forward_path = f"{messages}/{uid}/forward"
        api(port,"POST",forward_path,[401])
        api(port,"POST",forward_path,[403],cookie=cookie)
        forwarded = api(port,"POST",forward_path,[201],cookie=uc)[1]
        forwarded_content = forwarded["content"]
        assert forwarded_content["to"] == forwarded_content["cc"] == forwarded_content["bcc"] == ""
        assert not forwarded_content["references"] and "blind" not in forwarded_content["markdown"]
        assert forwarded_content["subject"] == "Fwd: Re: Thread"
        assert r"> Subject\: Re\: Thread" in forwarded_content["markdown"]
        assert "> Original body" in forwarded_content["markdown"]
        reply_path = f"{messages}/{uid}/reply"
        api(port,"POST",reply_path,[403],{"all":False},cookie)
        all_draft = api(port,"POST",reply_path,[201],{"all":True},uc)[1]
        assert all_draft["content"]["from"] == "support@example.org"
        assert all_draft["content"]["to"] == "team@example.net"
        assert all_draft["content"]["cc"] == "cc@example.net" and not all_draft["content"]["bcc"]
        reply = api(port,"POST",reply_path,[201],{"all":False},uc)[1]
        content = reply["content"]
        assert content["from"] == "support@example.org"
        assert content["to"] == user["login"] and content["subject"] == "Re: Thread"
        assert "> Original body" in content["markdown"] and content["cc"] == content["bcc"] == ""
        path = f"{draft_collection}/{reply['id']}"
        api(port,"PUT",path,[400],{"revision":1,"content":dict(content,references=["bad\r\nHeader: value"])},uc)
        api(port,"POST",f"{messages}/{uid}/trash",[204],cookie=uc)
        reader.select("Trash")
        assert reader.uid("search", None, "ANSWERED", "HEADER", "Message-ID", "parent@example.org")[1] == [b""]
        originals = reader.uid("search", None, "HEADER", "Message-ID", "parent@example.org")[1]
        assert len(originals[0].split()) == 1
        content["markdown"] = "Reply body" + content["markdown"]
        api(port,"PUT",path,[200],{"revision":1,"content":content},uc)
        api(port,"POST",path+"/send",[204],{"revision":2},uc)
        assert reader.noop()[0] == "OK"
        assert reader.uid("search", None, "ANSWERED", "HEADER", "Message-ID", "parent@example.org")[1] == originals
        reader.select("Inbox")
        last = reader.search(None,"ALL")[1][0].split()[-1]
        msg = BytesParser(policy=email_policy.default).parsebytes(reader.fetch(last,"(BODY.PEEK[])")[1][0][1])
        assert msg["From"].addresses[0].addr_spec == "support@example.org"
        assert str(msg["In-Reply-To"]) == "<parent@example.org>"
        assert str(msg["References"]).split() == ["<ancestor@example.org>", "<parent@example.org>"]
        assert "Original body" in msg.get_body(preferencelist=("plain",)).get_content()
        # Large attachments leave the small body available for preview, quoting and download.
        from email.message import EmailMessage
        from urllib.parse import unquote
        large = EmailMessage()
        large["Subject"] = "Attachment range test"
        large.set_content("Body")
        payload = bytes(range(256)) * 4097
        large.add_attachment(payload, maintype="application", subtype="octet-stream", filename=unicodedata.normalize("NFD", "../Café トゥㇷ゚ 자료.bin"))
        large.add_attachment(b"bounded=decode", maintype="application", subtype="octet-stream", cte="quoted-printable", filename="NUL.other.bin")
        # A MIME file can arrive without either a disposition or a filename.
        unnamed = EmailMessage()
        unnamed.set_content(b"unnamed binary\x00\xff", maintype="application", subtype="octet-stream")
        unnamed.replace_header("Content-Transfer-Encoding", "binary")
        unnamed.set_payload(b"unnamed binary\x00\xff")
        large.attach(unnamed)
        assert reader.append("Inbox",None,None,large.as_bytes(policy=email_policy.SMTP))[0] == "OK"
        uid = api(port,"GET",messages,[200],cookie=uc)[1]["items"][0]["uid"]
        detail = f"{messages}/{uid}"
        preview = api(port,"GET",detail,[200],cookie=uc)[1]
        assert preview["text"].strip() == "Body" and preview["html"] is None
        for action, options in [("reply",{"all":False}),("forward",None)]:
            quote = api(port,"POST",detail+"/"+action,[201],options,uc)[1]
            assert "> Body" in quote["content"]["markdown"] and not quote["attachments"]
            api(port,"DELETE",f"{draft_collection}/{quote['id']}",[204],{"revision":quote["revision"]},uc)
        for term in ["_NUL.other.bin", "NUL.other.bin", "attachment.bin", "トゥㇷ゚", "자료.bin", unicodedata.normalize("NFD", "자료.bin")]:
            hits = api(port,"POST",messages+"/search",[200],{"query":term},uc)[1]["items"]
            assert [row["uid"] for row in hits] == [uid], term
        files = detail + "/attachments"
        assert api(port,"GET",files,[200],cookie=uc)[1] == [{"id":1,"name":"Café トゥㇷ゚ 자료.bin"},{"id":2,"name":"_NUL.other.bin"},{"id":3,"name":"attachment.bin"}]
        forwarded = api(port,"POST",detail+"/forward?attachments=true",[201],cookie=uc)[1]
        assert [entry["name"] for entry in forwarded["attachments"]] == ["Café トゥㇷ゚ 자료.bin", "_NUL.other.bin", "attachment.bin"]
        forward_draft = f"{draft_collection}/{forwarded['id']}"
        content = dict(forwarded["content"], to=user["login"], subject="Forwarded files round trip")
        saved = api(port,"PUT",forward_draft,[200],{"revision":forwarded["revision"],"content":content},uc)[1]
        api(port,"POST",forward_draft+"/send",[204],{"revision":saved["revision"]},uc)
        reader.select("Inbox")
        hits = reader.uid("search", None, "SUBJECT", '"Forwarded files round trip"')[1][0].split()
        assert len(hits) == 1
        wire = reader.uid("fetch", hits[0], "(BODY.PEEK[])")[1][0][1]
        delivered = BytesParser(policy=email_policy.default).parsebytes(wire)
        expected_files = [("Café トゥㇷ゚ 자료.bin", payload), ("_NUL.other.bin", b"bounded=decode"),
                          ("attachment.bin", b"unnamed binary\x00\xff")]
        assert [(part.get_filename(), part.get_payload(decode=True))
                for part in delivered.iter_attachments()] == expected_files
        api(port,"GET",files+"/4",[404],cookie=uc)
        api(port,"GET",files+"/1",[403],cookie=cookie)
        for part,(name,expected) in enumerate(expected_files, 1):
            conn = http.client.HTTPSConnection("localhost",port,context=ctx,timeout=5)
            try:
                conn.request("GET",f"/api/{files}/{part}",headers={"Cookie":uc})
                resp = conn.getresponse()
                assert resp.status == 200 and resp.getheader("Content-Type") == "application/octet-stream"
                disposition = resp.getheader("Content-Disposition")
                assert disposition.startswith("attachment;") and "filename*=UTF-8''" in disposition
                assert unquote(disposition.split("filename*=UTF-8''")[1], errors="strict") == name
                assert resp.getheader("X-Content-Type-Options") == "nosniff"
                assert int(resp.getheader("Content-Length")) == len(expected)
                assert resp.read() == expected
            finally:
                conn.close()
    api(port,"PATCH",f"domains/{second}",[204],{"active":True},cookie)
    api(port,"DELETE",bob_rules,[403],{"sender":"policy.test"},uc)
    with imaplib.IMAP4_SSL("localhost",imaps,ssl_context=ctx,timeout=5) as bob_reader:
        bob_reader.login("bob@example.net","mailbox test passphrase")
        assert bob_reader.delete("Spam")[0] == "OK"
        with smtp_client(smtp) as sender:
            assert sender.ehlo("bounce-gateway.example")[0] == 250
            for envelope,subject in [("notice@policy.test","Filtered"),("friend@policy.test","Exception"),
                                     ("exception@policy.test","PersonalOverride"),("notice@sub.policy.test","Subdomain"),("","Bounce")]:
                assert not sender.sendmail(envelope,[user["login"],"bob@example.net"],
                    f"From: friend@policy.test\r\nSubject: {subject}\r\n\r\nMessage")
        assert bob_reader.select("Spam")[1] == [b"1"]
        assert bob_reader.search(None,"SUBJECT","Filtered")[1] == [b"1"]
        assert bob_reader.select("Inbox")[0] == "OK"
        assert bob_reader.search(None,"SUBJECT","Filtered")[1] == [b""]
        for subject in ["Exception","PersonalOverride","Subdomain","Bounce"]:
            assert bob_reader.search(None,"SUBJECT",subject)[1] != [b""]
        specimen = EmailMessage()
        specimen["From"] = "sender@unlisted.test"
        specimen["To"] = "bob@example.net"
        specimen["Subject"] = "Attachment inspection"
        specimen.set_content("Attachment classification fixture")
        header = bytearray(68)
        header[:2], header[60:64], header[64:] = b"MZ", (64).to_bytes(4, "little"), b"PE\0\0"
        specimen.add_attachment(bytes(header),maintype="application",subtype="octet-stream",filename="영수증.PDF")
        wire = specimen.as_bytes(policy=email_policy.SMTP)
        with smtp_client(smtp) as sender:
            assert sender.sendmail("sender@unlisted.test",["bob@example.net"],wire) == {}
        assert bob_reader.search(None,"SUBJECT",'"Attachment inspection"')[1] == [b""]
        assert bob_reader.select("Spam")[0] == "OK"
        match = bob_reader.search(None,"SUBJECT",'"Attachment inspection"')[1][0]
        assert len(match.split()) == 1
        stored = bob_reader.fetch(match,"(BODY.PEEK[])")[1][0][1]
        assert stored.startswith(b"Return-Path: <sender@unlisted.test>\r\nReceived:") and stored.endswith(wire)
    shared_plan = api(port, "PUT", f"domains/{second}/dns", [200], {
        "hostname": "mail.example.org", "ipv4": "8.8.8.8"
    }, cookie)[1]
    shared_zone = dns_export("example.net", 0)
    assert "; Publish in host zone: mail.example.org. IN A 8.8.8.8" in shared_zone.splitlines()
    assert not any(" IN A " in line for line in shared_zone.splitlines() if not line.startswith(";"))
    assert "@ IN MX 10 mail.example.org." in shared_zone.splitlines()
    shared_key = next(r for r in shared_plan["records"] if r["value"].startswith("v=DKIM1;"))
    assert shared_key["value"] != public["value"]
    verify_exported_zone(shared_plan, shared_zone)
    received = api(port,"GET",messages,[200],cookie=uc)[1]["items"]
    assert "Exception" not in [row["subject"] for row in received]
    spam_id = next(f["id"] for f in api(port,"GET","mail/folders",[200],cookie=uc)[1] if f["name"] == "Spam")
    spam_items = api(port,"GET",f"mail/folders/{spam_id}/messages",[200],cookie=uc)[1]["items"]
    exception = next(row for row in spam_items if row["subject"] == "Exception")
    # Restore the test message before subsequent folder deletion and quota checks.
    api(port, "POST", f"mail/folders/{spam_id}/messages/{exception['uid']}/classification",
        [204], {"spam":False}, uc)
    api(port, "DELETE", system_rules, [204], {"sender":system_rule["sender"]}, cookie)
    assert "Filtered" in [row["subject"] for row in received]
    bounce = next(row for row in received if row["subject"] == "Bounce")
    bounce_path = f"{messages}/{bounce['uid']}"
    bounce_preview = api(port,"GET",bounce_path,[200],cookie=uc)[1]
    bounce_spf = bounce_preview["spf"]
    assert bounce_preview["dmarc"]["domain"] == "policy.test"
    assert bounce_spf["identity"] == "helo" and bounce_spf["domain"] == "bounce-gateway.example"
    api(port,"DELETE",bob_rules,[204],{"sender":"POLICY.TEST"},cookie)
    assert api(port,"GET",bob_rules,[200],cookie=cookie)[1]["items"] == [{"sender":"friend@policy.test","spam":False}]
    bob_login = login(port, {"login":"bob@example.net","password":"mailbox test passphrase"})
    assert api(port, "GET", personal, [200], cookie=bob_login)[1]["items"] == [personal_rule]
    api(port, "DELETE", personal, [204], {"sender":personal_rule["sender"]}, bob_login)
    assert api(port, "GET", personal, [200], cookie=bob_login)[1]["items"] == []
    # Back up live WAL state and multi-megabyte MIME while a client is signed in.
    snapshot = root / "data/backups/operator snapshot"
    restored = root / "restored"
    def snapshot_cli(command, data_dir, path, ok=True):
        result = subprocess.run([binary, command, "--data-dir", str(data_dir), str(path)],
                                capture_output=True, timeout=30)
        assert (result.returncode == 0) == ok, result.stderr
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx, timeout=5) as source:
        source.login(user["login"], recovered)
        assert source.select("Inbox")[0] == "OK"
        validity = source.response("UIDVALIDITY")[1]
        next_uid = source.response("UIDNEXT")[1]
        assert int(validity[0]) > 0 and int(next_uid[0]) > bounce["uid"]
        assert source.uid("store", str(bounce["uid"]), "+FLAGS", r"(\Seen \Flagged)")[0] == "OK"
    manual_id = "f5b1cfcb-ace0-46fd-9905-f7a2defbe182"
    manual_api = "backups/" + manual_id
    manual_snapshot = root / "data/backups" / ("manual-" + manual_id)
    api(port, "GET", "backups/download", [401])
    api(port, "GET", "backups/download", [403], cookie=uc)
    api(port, "GET", "backups/download", [404], cookie=cookie)
    api(port, "GET", "backups", [401])
    api(port, "GET", "backups", [403], cookie=uc)
    api(port, "GET", "backups?limit=0", [400], cookie=cookie)
    (manual_snapshot.parent / "unfinished").mkdir()
    assert api(port, "GET", "backups", [200], cookie=cookie)[1] == {"items":[], "next":None}
    api(port, "PUT", manual_api, [401])
    api(port, "PUT", manual_api, [403], cookie=uc)
    api(port, "PUT", manual_api, [403], cookie=cookie, headers={"Origin":"https://other.test"})
    api(port, "PUT", "backups/invalid-name", [400], cookie=cookie)
    assert not manual_snapshot.exists()
    api(port, "PUT", manual_api, [204], cookie=cookie)
    snapshot_cli("verify-backup", root / "unused", manual_snapshot)
    verify_manual = "backups/" + manual_snapshot.name + "/verify"
    api(port, "POST", verify_manual, [401])
    api(port, "POST", verify_manual, [403], cookie=uc)
    api(port, "POST", verify_manual, [403], cookie=cookie, headers={"Origin":"https://other.test"})
    api(port, "POST", "backups/missing/verify", [404], cookie=cookie)
    api(port, "POST", "backups/..%2Fdatabase/verify", [400], cookie=cookie)
    api(port, "POST", verify_manual, [204], cookie=cookie)
    for action in ("backup_requested", "backup_verification_requested"):
        events = api(port, "POST", "audit/search", [200], {"query":manual_id, "action":action}, cookie)[1]["items"]
        assert [(e["actor"], e["subject"]) for e in events] == [(admin["login"], manual_snapshot.name)]
    original_seal = (manual_snapshot / "snapshot-v1.sha256").read_bytes()
    snapshot_cli("backup", root / "data", snapshot)
    first_page = api(port, "GET", "backups?limit=1", [200], cookie=cookie)[1]
    assert first_page == {"items":[manual_snapshot.name], "next":manual_snapshot.name}
    assert api(port, "GET", "backups?limit=1&after="+first_page["next"], [200], cookie=cookie)[1] == {
        "items":[snapshot.name], "next":None}
    snapshot_cli("verify-backup", root / "unused", snapshot)
    assert not (root / "unused").exists()
    snapshot_cli("backup", root / "data", snapshot, ok=False)
    snapshot_cli("restore", root / "data", snapshot, ok=False)
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx, timeout=5) as source:
        source.login(user["login"], recovered)
        source.select("Inbox")
        assert source.uid("store", str(bounce["uid"]), "-FLAGS", r"(\Seen \Flagged)")[0] == "OK"
    with smtp_client(smtp) as client:
        client.sendmail("sender@example.net", user["login"], "Subject: PostSnapshotOnly\r\n\r\nLater delivery")
    api(port, "PUT", manual_api, [204], cookie=cookie)
    assert (manual_snapshot / "snapshot-v1.sha256").read_bytes() == original_seal
    snapshot_cli("restore", restored, snapshot)
    restore_route = "backups/operator%20snapshot/restore"
    api(port, "POST", restore_route, [401])
    api(port, "POST", restore_route, [403], cookie=uc)
    api(port, "POST", restore_route, [403], cookie=cookie, headers={"Origin":"https://other.test"})
    api(port, "POST", "backups/..%2Fdatabase/restore", [400], cookie=cookie)
    api(port, "POST", restore_route, [204], cookie=cookie)
    api(port, "POST", restore_route, [409], cookie=cookie)
    events = api(port, "POST", "audit/search", [200], {"query":snapshot.name,"action":"backup_restore_requested"}, cookie)[1]["items"]
    assert [(e["actor"], e["subject"]) for e in events] == [(admin["login"], snapshot.name)]
    restored = root / "data/restores" / snapshot.name
    assert not (snapshot / "keys/remote-setup.token").exists()
    # Make one restored schedule due before starting the server, without opening a DNS page.
    with contextlib.closing(sqlite3.connect(restored / "database/mailserver.db")) as db, db:
        db.execute("DELETE FROM dns_verification WHERE domain=?", (domain,))
        db.execute("UPDATE dns_schedule SET due_at=0 WHERE domain=?", (domain,))
    with contextlib.ExitStack() as stack:
        silent = stack.enter_context(socketserver.ThreadingTCPServer(("127.0.0.1", 0), SilentRelay))
        worker = threading.Thread(target=silent.serve_forever, daemon=True)
        worker.start()
        stack.callback(worker.join)
        stack.callback(silent.shutdown)
        restored_routes = root / "restored-routes.json"
        restored_routes.write_text(json.dumps([
            {"domain":"example.org", "mode":"direct"},
            {"domain":"example.net", "mode":"relay", "host":"127.0.0.1", "port":silent.server_address[1]}
        ]))
        restored_port, restored_smtp, restored_imaps, _ = stack.enter_context(
            server(data_dir=restored, daily_backup_at="00:00", routes=restored_routes))
        config_result = subprocess.check_output([binary, "--data-dir", str(restored), "config"])
        assert json.loads(config_result)["daily_backup_at_utc"] == "00:00"
        assert json.loads(config_result)["backup_retention_days"] == 7
        deadline = time.monotonic() + 30
        while not (daily := sorted((restored / "backups").glob("daily-*/snapshot-v1.sha256"))):
            assert time.monotonic() < deadline, "Scheduled snapshot was not published"
            time.sleep(0.1)
        snapshot_cli("verify-backup", root / "unused", daily[-1].parent)
        api(restored_port, "GET", "session", [401], cookie=uc)
        restored_admin = login(restored_port, admin)
        schedule = api(restored_port, "GET", "backups/schedule", [200], cookie=restored_admin)[1]
        assert schedule == {"schedule":{"minute_utc":0,"retention_days":7},"managed_by_cli":True}
        api(restored_port, "PUT", "backups/schedule", [409], {"minute_utc":17}, cookie=restored_admin)
        deadline = time.monotonic() + 10
        while True:
            activity = api(restored_port, "GET", "statistics/overview", [200], cookie=restored_admin)[1]["backup_activity"]
            if activity["state"] == "waiting" and activity["last_completed_at"] is not None:
                assert 0 < activity["last_completed_at"] <= int(time.time())
                break
            assert time.monotonic() < deadline, activity
            time.sleep(0.1)
        assert api(restored_port, "POST", relay_probe, [409], cookie=restored_admin)[1]["error"] == "relay_not_configured"
        assert api(restored_port, "POST", f"domains/{second}/relay-test", [504],
                   cookie=restored_admin, timeout=43)[1]["error"] == "relay_test_timeout"
        assert daily[-1].parent.name in api(restored_port, "GET", "backups", [200], cookie=restored_admin)[1]["items"]
        api(restored_port, "POST", "backups/" + daily[-1].parent.name + "/verify", [204], cookie=restored_admin)
        deadline = time.monotonic() + 35
        while True:
            observed = api(restored_port, "GET", dns_path, [200], cookie=restored_admin)[1]
            if observed["verification"] is not None:
                assert len(observed["verification"]["results"]) == len(observed["records"])
                break
            assert time.monotonic() < deadline, "scheduled DNS check never completed"
            time.sleep(0.2)
        assert public in api(restored_port, "GET", dns_path, [200], cookie=restored_admin)[1]["records"]
        new_cookie = login(restored_port, dict(user, password=recovered))
        saved_preview = api(restored_port, "GET", bounce_path, [200], cookie=new_cookie)[1]
        assert saved_preview["spf"] == bounce_spf
        assert saved_preview["dmarc"] == bounce_preview["dmarc"]
        assert api(restored_port, "GET", files, [200], cookie=new_cookie)[1][0]["name"] == "Café トゥㇷ゚ 자료.bin"
        with imaplib.IMAP4_SSL("localhost", restored_imaps, ssl_context=ctx) as saved:
            saved.login(user["login"], recovered)
            saved.select("Inbox")
            assert saved.response("UIDVALIDITY")[1] == validity
            assert saved.response("UIDNEXT")[1] == next_uid
            status, flags = saved.uid("fetch", str(bounce["uid"]), "(FLAGS)")
            assert status == "OK" and {br"\Seen", br"\Flagged"}.issubset(imaplib.ParseFlags(flags[0]))
            restored_rows = api(restored_port, "GET", messages, [200], cookie=new_cookie)[1]["items"]
            assert next(row for row in restored_rows if row["uid"] == bounce["uid"])["flags"] & 5 == 5
            assert saved.search(None, "SUBJECT", "PostSnapshotOnly")[1] == [b""]
            raw = saved.uid("fetch", str(uid), "(BODY.PEEK[])")[1][0][1]
            assert next(BytesParser(policy=email_policy.default).parsebytes(raw).iter_attachments()).get_payload(decode=True) == payload
            with smtp_client(restored_smtp) as sender:
                assert not sender.sendmail("sender@example.net", user["login"],
                    "Subject: FirstAfterRestore\r\n\r\nRestored delivery")
            assert saved.noop()[0] == "OK"
            assert saved.uid("search", None, "SUBJECT", "FirstAfterRestore")[1] == next_uid
    damaged = next((snapshot / "messages").iterdir())
    with damaged.open("r+b") as file:
        first = file.read(1)
        file.seek(0)
        file.write(bytes([first[0] ^ 1]))
    assert api(port, "POST", "backups/operator%20snapshot/verify", [422], cookie=cookie)[1]["error"] == "backup_verification_failed"
    attempts = api(port, "POST", "audit/search", [200],
                   {"query":snapshot.name, "action":"backup_verification_requested"}, cookie)[1]["items"]
    assert [(e["actor"], e["subject"]) for e in attempts] == [(admin["login"], snapshot.name)]
    snapshot_cli("verify-backup", root / "unused", snapshot, ok=False)
    restored.rename(root / "previous-api-restore")
    assert api(port, "POST", restore_route, [422], cookie=cookie)[1]["error"] == "backup_verification_failed"
    assert not restored.exists()
    rejected = root / "corrupt-restore"
    snapshot_cli("restore", rejected, snapshot, ok=False)
    assert not rejected.exists()
    # User feedback moves this entry only, retaining the original bytes, flags and quota.
    other = login(port, {"login":"bob@example.net","password":"mailbox test passphrase"})
    route = detail + "/classification"
    for denied, status in [(None,401),(cookie,403),(other,403)]:
        api(port,"POST",route,[status],{"spam":True},denied)
    api(port,"POST",route,[400],{"spam":False},uc)
    used = api(port,"GET","statistics",[200],cookie=cookie)[1]["mailbox_bytes"]
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx, timeout=5) as reader:
        reader.login(user["login"], recovered)
        reader.select("Inbox")
        reader.uid("store",str(uid),"+FLAGS",r"(\Flagged)")
        before = reader.uid("fetch", str(uid), "(BODY.PEEK[])")[1][0][1]
        assert reader.delete("Spam")[0] == "OK"
        sequence = reader.uid("fetch",str(uid),"(UID)")[1][0].split()[0]
        with idle_notifications(reader, b"* " + sequence + b" EXPUNGE\r\n"):
            api(port,"POST",route,[204],{"spam":True},uc)
        api(port,"POST",route,[404],{"spam":True},uc)
        assert reader.select("Spam")[1] == [b"1"]
        assert reader.fetch("1","(BODY.PEEK[])")[1][0][1] == before
        assert b"\\Flagged" in reader.fetch("1","(FLAGS)")[1][0]
        spam = next(f for f in api(port,"GET","mail/folders",[200],cookie=uc)[1] if f["name"]=="Spam")
        spam_path = f"mail/folders/{spam['id']}/messages"
        spam_uid = api(port,"GET",spam_path,[200],cookie=uc)[1]["items"][0]["uid"]
        feedback = f"{spam_path}/{spam_uid}/classification"
        api(port,"POST",feedback,[400],{"spam":True},uc)
        with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx, timeout=8) as inbox_watcher:
            inbox_watcher.login(user["login"], recovered)
            count = int(inbox_watcher.select("Inbox")[1][0])
            with idle_notifications(inbox_watcher, f"* {count+1} EXISTS\r\n".encode()):
                with idle_notifications(reader, b"* 1 EXPUNGE\r\n"):
                    api(port,"POST",feedback,[204],{"spam":False},uc)
        assert reader.select("Spam")[1] == [b"0"]
        reader.select("Inbox")
        found = reader.uid("search", None, "SUBJECT", '"Attachment range test"')[1][0].split()
        assert len(found)==1 and found[0]!=str(uid).encode()
        assert reader.uid("fetch",found[0],"(BODY.PEEK[])")[1][0][1] == before
        archive_route = messages + "/" + found[0].decode() + "/archive"
        for denied, status in [(None,401),(cookie,403),(other,403)]:
            api(port,"POST",archive_route,[status],cookie=denied)
        assert reader.delete("Archive")[0] == "OK"
        api(port,"POST",archive_route,[204],cookie=uc)
        api(port,"POST",archive_route,[404],cookie=uc)
        assert reader.select("Archive")[1] == [b"1"]
        assert reader.fetch("1","(BODY.PEEK[])")[1][0][1] == before
        assert b"\\Flagged" in reader.fetch("1","(FLAGS)")[1][0]
    assert api(port,"GET","statistics",[200],cookie=cookie)[1]["mailbox_bytes"] == used
    # Simulate a read failure only in this disposable integration database.
    with contextlib.closing(sqlite3.connect(root / "data/database/mailserver.db")) as db, db:
        db.execute("ALTER TABLE principals RENAME TO temporarily_unavailable_principals")
        try:
            assert api(port, "GET", "health", [503])[1] == {"error":"storage_unavailable"}
        finally:
            db.execute("ALTER TABLE temporarily_unavailable_principals RENAME TO principals")
    assert api(port, "GET", "health", [200])[1] == {"status":"ready"}
    # Exercise mailbox forwarding through the HTTPS and TLS submission entry points.
    forward_path = "mail/forward-destination"
    target = {"address": "confirmed@external.test"}
    api(port, "POST", forward_path + "/active", [401], target)
    api(port, "POST", forward_path + "/active", [400], target, uc)
    api(port, "POST", forward_path, [202], target, uc)
    with contextlib.closing(sqlite3.connect(root / "data/database/mailserver.db")) as db:
        # This fixture's loopback relay always defers mail. Read its spooled confirmation.
        query = "SELECT original FROM delivery_queue WHERE recipient=? ORDER BY id"
        jobs = lambda: db.execute(query, (target["address"],)).fetchall()
        [(message_id,)] = jobs()
        confirmation = (root / "data/messages" / message_id).read_bytes()
        code = re.search(rb"(?m)^([a-f0-9]{64})\r?$", confirmation).group(1).decode()
        api(port, "POST", forward_path + "/confirm", [204], {"code":code}, uc)
        assert not api(port, "GET", forward_path, [200], cookie=uc)[1]["enabled"]
        api(port, "POST", forward_path + "/active", [204], target, uc)
        # Move the previous request outside its cooldown so the replacement can be tested now.
        db.execute("UPDATE forward_destinations SET requested_at=0 WHERE account=?", (alice,))
        db.commit()
        replacement = {"address":"replacement@external.test"}
        api(port, "POST", forward_path, [202], replacement, uc)
        [(replacement_id,)] = db.execute(query,(replacement["address"],)).fetchall()
        replacement_mail = (root / "data/messages" / replacement_id).read_bytes()
        replacement_code = re.search(rb"(?m)^([a-f0-9]{64})\r?$", replacement_mail).group(1).decode()
        cancel_path = forward_path + "/pending"
        api(port, "DELETE", cancel_path, [401], replacement)
        api(port, "DELETE", cancel_path, [409], target, uc)
        api(port, "DELETE", cancel_path, [204], replacement, uc)
        assert api(port,"GET",forward_path,[200],cookie=uc)[1] == {
            "verified":target["address"], "enabled":True, "pending":None, "expires_at":None}
        api(port, "POST", forward_path + "/confirm", [400], {"code":replacement_code}, uc)
        api(port, "POST", forward_path, [409], replacement, uc)
        draft = api(port, "POST", draft_collection, [201],
                    {"to":user["login"],"subject":"Forward webmail","markdown":"Local copy"}, uc)[1]
        api(port, "POST", f"{draft_collection}/{draft['id']}/send", [204], {"revision":draft["revision"]}, uc)
        with submission_client(submission) as client:
            client.login(user["login"], recovered)
            mail = f"From: {user['login']}\r\nSubject: Forward submission\r\n\r\nLocal copy"
            assert not client.sendmail(user["login"], [user["login"]], mail)
            assert len(jobs()) == 3
            api(port, "DELETE", forward_path + "/active", [204], cookie=uc)
            assert not client.sendmail(user["login"], [user["login"]], mail)
            assert len(jobs()) == 3
    # Generate enough actual administrative changes to cross the streaming export boundary.
    for index in range(102):
        api(port, "PATCH", f"accounts/{bob}", [204], {"active":bool(index % 2)}, cookie)
    filters = {"query":"BOB@", "action":"account_disabled"}
    first = api(port,"POST","audit/search?limit=3",[200],filters,cookie)[1]
    api(port, "PATCH", f"accounts/{bob}", [204], {"active":False}, cookie)
    api(port, "PATCH", f"accounts/{bob}", [204], {"active":True}, cookie)
    second_page = api(port,"POST",f"audit/search?limit=3&after={first['next']}",[200],filters,cookie)[1]
    matches = first["items"] + second_page["items"]
    assert len(matches) == 6 and all(e["action"]=="account_disabled" and "bob@" in e["subject"] for e in matches)
    assert all(a["id"]>b["id"] for a,b in zip(matches,matches[1:]))
    conn = http.client.HTTPSConnection("localhost", port, context=ctx, timeout=5)
    try:
        conn.request("GET", "/api/audit/export", headers={"Cookie":cookie})
        response = conn.getresponse()
        assert response.status==200 and response.getheader("Content-Type")=="application/x-ndjson"
        assert "attachment" in response.getheader("Content-Disposition")
        exported = [json.loads(line) for line in response.read().splitlines()]
    finally:
        conn.close()
    with contextlib.closing(sqlite3.connect(root / "data/database/mailserver.db")) as db:
        db.row_factory = sqlite3.Row
        expected_events = [dict(r) for r in db.execute("SELECT * FROM admin_events ORDER BY id DESC")]
    assert len(exported)>100 and exported==expected_events
    # Change routing after the server accepts both recipients and starts DATA.
    # Retry on the same connection and check both mailboxes for partial commits.
    def message_count(session):
        folders = api(port, "GET", "mail/folders", [200], cookie=session)[1]
        return sum(folder["messages"] for folder in folders)

    bob_credentials = {"login":"bob@example.net", "password":"mailbox test passphrase"}
    for entity in (f"accounts/{bob}", f"domains/{second}"):
        bob_cookie = login(port, bob_credentials)
        before = (message_count(uc), message_count(bob_cookie))
        with smtp_client(smtp) as incoming:
            assert incoming.ehlo()[0] == 250
            assert incoming.mail("")[0] == 250
            for address in (user["login"], bob_credentials["login"]):
                assert incoming.rcpt(address)[0] == 250
            assert incoming.docmd("DATA")[0] == 354
            api(port, "PATCH", entity, [204], {"active":False}, cookie)
            body = b"From: postmaster@example.test\r\nSubject: Routing change\r\n\r\nDelivery test\r\n"
            incoming.send(body + b".\r\n")
            assert incoming.getreply()[0] == 451
            assert incoming.mail("")[0] == 250
            assert incoming.rcpt(bob_credentials["login"])[0] == 550
            assert incoming.rset()[0] == 250
            api(port, "GET", "session", [401], cookie=bob_cookie)
            api(port, "PATCH", entity, [204], {"active":True}, cookie)
            api(port, "GET", "session", [401], cookie=bob_cookie)
            bob_cookie = login(port, bob_credentials)
            assert (message_count(uc), message_count(bob_cookie)) == before
            assert not incoming.sendmail("", [user["login"], bob_credentials["login"]], body)
            assert (message_count(uc), message_count(bob_cookie)) == (before[0]+1, before[1]+1)

    before = message_count(uc)
    with contextlib.closing(submission_client(submission)) as submit:
        submit.login(bob_credentials["login"], bob_credentials["password"])
        assert submit.mail(bob_credentials["login"])[0] == 250
        assert submit.rcpt(user["login"])[0] == 250
        assert submit.docmd("DATA")[0] == 354
        submit.send(b"From: bob@example.net\r\nSubject: Interrupted submission\r\n\r\n")
        api(port, "PATCH", f"accounts/{bob}", [204], {"active":False}, cookie)
        submit.send(b"Body\r\n.\r\n")
        assert submit.getreply() == (421, b"4.7.0 Session ended")
        assert submit.file.readline() == b""
    api(port, "PATCH", f"accounts/{bob}", [204], {"active":True}, cookie)
    assert message_count(uc) == before
    app_path = "preferences/app-passwords"
    app = api(port, "POST", app_path, [201], {"label":"Phone"}, uc)[1]
    items = api(port, "GET", app_path, [200], cookie=uc)[1]
    assert len(items) == 1 and set(items[0]) == {"id", "label", "created"}
    api(port, "POST", "session", [401], {"login":user["login"], "password":app["password"]})
    with revocable_imap(imaps) as phone, contextlib.closing(submission_client(submission)) as submit:
        phone.login(user["login"], app["password"])
        submit.login(user["login"], app["password"])
        active = api(port,"GET","preferences/sessions?limit=200",[200],cookie=uc)[1]["items"]
        assert {s["source"] for s in active if s.get("app_label")=="Phone"} == {"smtp","imap"}
        api(port, "DELETE", f"{app_path}/{app['id']}", [204], cookie=uc)
        assert submit.mail(user["login"])[0] == 421
        try:
            phone.noop()
            raise AssertionError("Revoked IMAP app session remained active")
        except imaplib.IMAP4.abort:
            pass
    assert api(port, "GET", app_path, [200], cookie=uc)[1] == []
    recent = api(port,"GET","preferences/login-history?limit=100",[200],cookie=uc)[1]["items"]
    assert {e["source"] for e in recent if e.get("app_label")=="Phone"} == {"smtp","imap"}
    assert all("app_label" not in e for e in recent if not e["success"])
    assert app["password"] not in json.dumps(recent)
    own_sessions = api(port,"GET","preferences/sessions?limit=200",[200],cookie=uc)[1]["items"]
    assert all(s.get("app_label") != "Phone" for s in own_sessions)
    admin_events = api(port,"GET","preferences/login-history?limit=100",[200],cookie=cookie)[1]["items"]
    assert all(e.get("app_label") != "Phone" for e in admin_events)
    factor_path = "preferences/two-factor"
    assert api(port, "GET", factor_path, [200], cookie=uc)[1] is False
    seed = api(port, "POST", factor_path, [200], cookie=uc)[1]
    def authenticator_code(counter):
        digest = hmac.digest(base64.b32decode(seed), counter.to_bytes(8, "big"), "sha1")
        offset = digest[-1] & 15
        return f"{(int.from_bytes(digest[offset:offset+4], 'big') & 0x7fffffff) % 1000000:06}"
    if time.time() % 30 > 27:
        time.sleep(3)
    counter = int(time.time()) // 30
    token_code = authenticator_code(counter)
    app = api(port, "POST", app_path, [201], {"label":"Authenticator test"}, uc)[1]
    previous_session = login(port, {"login":user["login"],"password":recovered})
    api(port, "PUT", factor_path, [204], {"password":recovered,"secret":seed,"code":authenticator_code(counter-1)}, uc)
    guide = api(port, "GET", client_path, [200], cookie=uc)[1]
    assert guide["app_password_required"] is True
    [endpoint] = guide["imap"]
    with imaplib.IMAP4_SSL(endpoint["hostname"], endpoint["port"], ssl_context=ctx, timeout=5) as guided:
        assert guided.login(guide["email"], app["password"])[0] == "OK"
    assert api(port, "GET", factor_path, [200], cookie=uc)[1] is True
    api(port, "GET", "session", [401], cookie=previous_session)
    web_login = {"login":user["login"], "password":recovered}
    assert api(port, "POST", "session", [401], web_login)[1]["error"] == "factor_required"
    with submission_client(submission) as submit:
        try:
            submit.login(user["login"], recovered)
            raise AssertionError("Submission accepted the primary password")
        except smtplib.SMTPAuthenticationError:
            pass
        submit.login(user["login"], app["password"])
    assert api(port, "POST", "session", [401], {**web_login,"code":"12"})[1]["error"] == "invalid_credentials"
    web_login["code"] = token_code
    new_session = login(port, web_login)
    api(port, "POST", "session", [401], web_login)
    api(port, "PUT", factor_path, [403], {"password":recovered,"code":token_code}, uc)
    api(port, "PUT", factor_path, [204], {"password":recovered,"code":authenticator_code(counter+1)}, uc)
    api(port, "GET", "session", [401], cookie=new_session)
    api(port, "DELETE", f"{app_path}/{app['id']}", [204], cookie=uc)
    assert api(port, "GET", factor_path, [200], cookie=uc)[1] is False
    assert api(port, "GET", client_path, [200], cookie=uc)[1]["app_password_required"] is False
    # The resolver treats .invalid as nonexistent locally. Verify the complete
    # inspection -> checked export workflow using this disposable domain.
    export_domain = api(port,"POST","domains",[201],{"name":"policy-export.invalid"},cookie)[1]["id"]
    export_dns = f"domains/{export_domain}/dns"
    api(port,"PUT",export_dns,[200],{"hostname":"mail.policy-export.invalid","ipv4":"8.8.8.8"},cookie)
    dmarc_check = api(port,"POST",export_dns+"/dmarc",[200],cookie=cookie)[1]
    if dmarc_check["state"] == "unreachable":
        assert api(port,"POST",export_dns+"/zone",[503],expected_policy,cookie)[1]["error"] == "zone_lookup_failed"
    else:
        assert dmarc_check["suggestion"] == expected_policy["dmarc"]
        exported_zone = api(port,"POST",export_dns+"/zone",[200],expected_policy,cookie)[1]
        assert '_dmarc IN TXT "v=DMARC1; p=none"\n' in exported_zone
        assert "@ IN MX 10 mail.policy-export.invalid." in exported_zone
        assert api(port,"POST",export_dns+"/zone",[409],{"dmarc":"v=DMARC1; p=reject"},cookie)[1]["error"] == "zone_policy_changed"
    long_password = "x" * 1024
    api(port, "PUT", f"accounts/{bob}/password", [204], {"new_password":long_password}, cookie)
    with submission_client(submission) as submit:
        assert submit.login("bob@example.net", long_password, initial_response_ok=False)[0] == 235
    for challenged in (True, False):
        with contextlib.closing(submission_client(submission)) as submit:
            assert submit.ehlo()[0] == 250
            if challenged:
                assert submit.docmd("AUTH PLAIN")[0] == 334
            submit.send(b"A" * 12287 + b"\r\nNOOP\r\n")
            assert submit.getreply()[0] == 500
            assert submit.file.readline() == b""
    # Replace both PEMs in the disposable data set while an authenticated IMAPS session is open.
    renewed_context = ssl.create_default_context(cafile=str(root / "renewed-chain.pem"))
    expected = ssl.PEM_cert_to_DER_cert((root / "renewed-chain.pem").read_text())
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx, timeout=5) as held:
        held.login(user["login"], recovered)
        (root / "renewed-chain.pem").replace(root / "chain.pem")
        deadline = time.monotonic() + 25
        while "Could not reload configured TLS certificate" not in (root/"service.log").read_text(errors="replace"):
            assert time.monotonic() < deadline, "Partial TLS replacement was not observed"
            time.sleep(0.1)
        assert api(port, "GET", "health", [200])[1] == {"status":"ready"}
        assert api(port, "GET", "statistics/overview", [200], cookie=cookie)[1]["dashboard_tls"] == initial_tls
        assert api(port, "GET", dns_path, [200], cookie=cookie)[1]["mail_tls"] == mail_tls
        (root / "renewed-key.pem").replace(root / "key.pem")
        deadline = time.monotonic() + 25
        while "Reloaded configured TLS certificate" not in (root/"service.log").read_text(errors="replace"):
            assert time.monotonic() < deadline, "Renewed TLS certificate was not loaded"
            time.sleep(0.1)
        conn = http.client.HTTPSConnection("localhost", port, context=renewed_context, timeout=5)
        try:
            conn.connect()
            assert conn.sock.getpeercert(binary_form=True) == expected
            peer_expiry = ssl.cert_time_to_seconds(conn.sock.getpeercert()["notAfter"])
            conn.request("GET","/api/statistics/overview", headers={"Cookie":cookie})
            response = conn.getresponse()
            assert response.status == 200
            tls = json.loads(response.read())["dashboard_tls"]
            assert tls["status"] == "current" and tls["expires_at"] == peer_expiry
            assert tls["expires_at"] > initial_tls["expires_at"]
            conn.request("GET", "/api/" + dns_path, headers={"Cookie":cookie})
            response = conn.getresponse()
            assert response.status == 200
            assert json.loads(response.read())["mail_tls"] == {
                "state":"active", "hostname_matches":True, "validity":tls}
            conn.request("GET", "/api/" + client_path, headers={"Cookie":uc})
            response = conn.getresponse()
            assert response.status == 200
            guide = json.loads(response.read())
            for service in ["imap", "submission"]:
                assert guide[service][0]["local_host"] == "127.0.0.1"
                assert guide[service][0]["mail_tls"] == {"state":"active","hostname_matches":True,"validity":tls}
        finally:
            conn.close()
        with smtp_client(smtp) as inbound:
            inbound.starttls(context=renewed_context)
            assert inbound.sock.getpeercert(binary_form=True) == expected
        with smtplib.SMTP_SSL("localhost", submission, context=renewed_context, timeout=5) as submit:
            assert submit.sock.getpeercert(binary_form=True) == expected
        with imaplib.IMAP4_SSL(guide["imap"][0]["local_host"], imaps, ssl_context=renewed_context, timeout=5) as fresh:
            assert fresh.sock.getpeercert(binary_form=True) == expected
        assert held.noop()[0] == "OK"
assert cli_status() == (3, "Stopped")
proc = subprocess.Popen([binary, "run", "--no-dashboard", "--data-dir", str(root / "data")], stderr=subprocess.DEVNULL)
try:
    deadline = time.monotonic() + 5
    while cli_status() != (0, "Running"):
        assert proc.poll() is None and time.monotonic() < deadline
        time.sleep(0.02)
    assert json.loads(cli_status("config")[1]) == {"hostname":"localhost", "default_delivery":"direct_mx", "log_level":"info", "listeners":[]}
finally:
    proc.kill()
    proc.wait(5)
assert cli_status("config") == (1, "")
assert cli_status() == (3, "Stopped")

# Restart with STARTTLS-only client ports. Discover both OS-assigned ports through
# the CLI and exchange a local message using the credentials retained on disk.
proc = subprocess.Popen([
    binary, "run", "--data-dir", str(root / "data"), "--log-level", "warn",
    "--hostname", "mail.example.org", "--tls-cert", str(root / "chain.pem"),
    "--tls-key", str(root / "key.pem"), "--imap-listen", "127.0.0.1:0",
    "--submission-listen", "127.0.0.1:0",
], stderr=subprocess.PIPE)
try:
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline and proc.poll() is None:
        code, output = cli_status("config")
        if code == 0:
            break
        time.sleep(0.05)
    else:
        raise AssertionError("Restart did not publish its STARTTLS listeners")
    current = json.loads(output)
    assert current["hostname"] == "mail.example.org"
    endpoints = {row["protocol"]: row["address"] for row in current["listeners"]}
    assert set(endpoints) == {"submission_starttls", "imap_starttls"}
    def local_port(protocol):
        host, port = endpoints[protocol].rsplit(":", 1)
        assert host == "127.0.0.1" and int(port) > 0
        return int(port)

    message_id = "<restart-starttls@example.org>"
    with smtp_client(local_port("submission_starttls")) as sender:
        sender.ehlo()
        assert sender.has_extn("starttls") and not sender.has_extn("auth")
        assert sender.has_extn("help") and b"STARTTLS" in sender.help().split()
        assert b"AUTH" not in sender.help().split()
        sender.starttls(context=renewed_context)
        sender.ehlo()
        assert b"STARTTLS" not in sender.help().split()
        assert sender.help("AUTH") == b"AUTH PLAIN [initial-response]"
        sender.login(user["login"], recovered)
        assert b"AUTH" not in sender.help().split()
        assert sender.sendmail(user["login"], [user["login"]],
                               f"From: {user['login']}\r\nMessage-ID: {message_id}\r\n\r\nRestart delivery\r\n") == {}
    with imaplib.IMAP4("localhost", local_port("imap_starttls"), timeout=5) as inbox:
        assert "STARTTLS" in inbox.capabilities and "LOGINDISABLED" in inbox.capabilities
        inbox.starttls(renewed_context)
        inbox.login(user["login"], recovered)
        assert inbox.select("Inbox", readonly=True)[0] == "OK"
        status, ids = inbox.uid("search", None, "HEADER", "Message-ID", message_id)
        assert status == "OK" and len(ids[0].split()) == 1
        status, rows = inbox.uid("fetch", ids[0], "(BODY.PEEK[TEXT])")
        assert status == "OK" and rows[0][1] == b"Restart delivery\r\n"
finally:
    proc.terminate()
    proc.communicate(timeout=10)
assert cli_status("config") == (1, "")

# A directory with surviving mail storage must not be reported as a fresh installation.
(root / "data/database/mailserver.db").rename(root / "saved.db")
assert cli_status()[0] == 1
