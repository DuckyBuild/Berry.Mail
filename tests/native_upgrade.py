"""Check a populated mailbox across two native builds and a pre-upgrade restore."""
import contextlib
from email import policy
from email.message import EmailMessage
from email.parser import BytesParser
import imaplib
import json
import secrets
import re
import smtplib
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "benchmarks"))
from login_load import create_accounts, create_domain, mail_ports, provisioning_request, session_cookie


@contextlib.contextmanager
def running(binary, data):
    log_path = data.parent / "upgrade-server.log"
    with log_path.open("wb") as log:
        process = subprocess.Popen([binary, "run", "--data-dir", data, "--local-tls",
                                    "--https-listen", "127.0.0.1:0", "--imaps-listen", "127.0.0.1:0",
                                    "--submissions-listen", "127.0.0.1:0"], stderr=log)
        try:
            deadline = time.monotonic() + 15
            while process.poll() is None and time.monotonic() < deadline:
                match = re.search(rb"Local HTTPS listener bound[^\n]*127\.0\.0\.1:(\d+)",
                                  log_path.read_bytes())
                if match:
                    break
                time.sleep(0.05)
            else:
                raise RuntimeError("Test server did not start")
            tls = ssl.create_default_context(cafile=str(data / "certificates/dashboard-local.pem"))
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}),
                                                 urllib.request.HTTPSHandler(context=tls))
            yield opener, f"https://127.0.0.1:{int(match[1])}/api/", tls
        finally:
            process.terminate()
            process.wait(timeout=15)


def read_settings(opener, base, path, cookie):
    request = urllib.request.Request(base + path, headers={"Cookie": cookie})
    with opener.open(request, timeout=10) as response:
        return json.load(response)


def signing_identity(plan):
    [dkim] = [record for record in plan["records"]
              if record["kind"] == "TXT" and record["value"].startswith("v=DKIM1;")]
    assert dkim["value"].split("p=", 1)[1].strip()
    return dkim["fqdn"], dkim["value"]


def submit(ports, tls, account, body, attachment=None):
    address = account["login"]
    message = f"From: {address}\r\nSubject: Upgrade\r\n\r\n{body}\r\n"
    if attachment is not None:
        mime = EmailMessage(policy=policy.SMTP)
        mime["From"] = mime["To"] = address
        mime["Subject"] = "업그레이드 확인"
        mime.set_content(body)
        mime.add_attachment(attachment, maintype="application", subtype="octet-stream", filename="검증.bin")
        message = mime.as_bytes()
    with smtplib.SMTP_SSL("localhost", ports["submission"], context=tls, timeout=10) as smtp:
        smtp.login(address, account["password"])
        assert not smtp.sendmail(address, address, message)


def mailbox(ports, tls, account, mark=False):
    with imaplib.IMAP4_SSL("localhost", ports["imap"], ssl_context=tls, timeout=10) as client:
        client.login(account["login"], account["password"])
        assert client.select("INBOX") == ("OK", [b"1"])
        validity = client.response("UIDVALIDITY")[1][0]
        status, [uid] = client.uid("SEARCH", None, "ALL")
        assert status == "OK" and uid.isdigit()
        if mark:
            assert client.uid("STORE", uid, "+FLAGS", r"(\Flagged)")[0] == "OK"
        status, rows = client.uid("FETCH", uid, "(FLAGS BODY.PEEK[])")
        assert status == "OK" and b"\\Flagged" in rows[0][0]
        return validity, uid, rows[0][1]


def main():
    old, current = (Path(argument).resolve() for argument in sys.argv[1:])
    with tempfile.TemporaryDirectory() as tmp:
        data, backup, restored = (Path(tmp) / name for name in ("data", "backup", "restored"))
        with running(old, data) as (opener, base, tls):
            administrator = {"login":"benchmark", "password":secrets.token_urlsafe(32)}
            provisioning_request(opener, base, "setup", administrator, 201)
            admin = session_cookie(opener, base, administrator)
            domain = create_domain(opener, base, admin)
            dns_path = f"domains/{domain}/dns"
            dns_settings = {"hostname":"mail.benchmark.test", "ipv4":"8.8.8.8"}
            plan = provisioning_request(opener, base, dns_path, dns_settings, 200, admin, method="PUT")
            expected_identity = signing_identity(plan)
            [account] = create_accounts(opener, base, admin, 1, domain)
            user = session_cookie(opener, base, account)
            provisioning_request(opener, base, "preferences/language", {"locale":"ko"}, 204, user, method="PUT")
            ports = mail_ports(opener, base, user)
            attachment = bytes(range(256)) * 32
            submit(ports, tls, account, "Saved body", attachment)
            expected = mailbox(ports, tls, account, mark=True)
            parsed = BytesParser(policy=policy.default).parsebytes(expected[2])
            assert parsed["Subject"] == "업그레이드 확인"
            assert parsed.get_body().get_content().strip() == "Saved body"
            [part] = parsed.iter_attachments()
            assert part.get_filename() == "검증.bin" and part.get_payload(decode=True) == attachment
        subprocess.run([old, "--data-dir", data, "backup", backup], check=True)
        migrated = Path(tmp) / "restored-by-current"
        for binary, directory in [(current, data), (old, restored), (current, migrated)]:
            if directory != data:
                subprocess.run([binary, "--data-dir", directory, "restore", backup], check=True)
            with running(binary, directory) as (opener, base, tls):
                admin = session_cookie(opener, base, administrator)
                user = session_cookie(opener, base, account)
                plan = read_settings(opener, base, dns_path, admin)
                assert signing_identity(plan) == expected_identity
                assert all(plan["settings"][key] == value for key, value in dns_settings.items())
                assert read_settings(opener, base, "preferences/language", user)["locale"] == "ko"
                ports = mail_ports(opener, base, user)
                assert mailbox(ports, tls, account) == expected
                if directory != restored:
                    submit(ports, tls, account, "After upgrade")
                    with imaplib.IMAP4_SSL("localhost", ports["imap"], ssl_context=tls, timeout=10) as client:
                        client.login(account["login"], account["password"])
                        assert client.select("INBOX", readonly=True) == ("OK", [b"2"])
                        assert client.response("UIDVALIDITY")[1][0] == expected[0]
                        status, [uids] = client.uid("SEARCH", None, "ALL")
                        first, second = uids.split()
                        assert status == "OK" and first == expected[1] and int(second) > int(first)
                        status, rows = client.uid("FETCH", second, "(BODY.PEEK[TEXT])")
                        assert status == "OK" and rows[0][1] == b"After upgrade\r\n"
            subprocess.run([binary, "--data-dir", directory, "doctor"], check=True)


if __name__ == "__main__":
    main()
