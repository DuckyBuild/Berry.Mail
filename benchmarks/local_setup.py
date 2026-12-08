"""Verify first delivery through the local HTTPS, submission and IMAPS listeners."""
import imaplib
import secrets
import smtplib

from login_load import create_accounts, create_admin_session, create_domain, mail_ports, provisioning_request, session_cookie


def first_delivery(opener, base, context):
    admin = create_admin_session(opener, base)
    domain = create_domain(opener, base, admin)
    hostname = "mx.benchmark.test"
    plan = provisioning_request(opener, base, f"domains/{domain}/dns", {"hostname": hostname},
                                200, admin, method="PUT")
    if not any(row["kind"] == "MX" and row["value"] == hostname + "." for row in plan["records"]):
        raise RuntimeError("Local setup did not generate the expected MX")
    if not any(row["kind"] == "TXT" and row["value"].startswith("v=DKIM1;") for row in plan["records"]):
        raise RuntimeError("Local setup did not generate a DKIM record")

    [account] = create_accounts(opener, base, admin, 1, domain)
    address = account["login"]
    ports = mail_ports(opener, base, session_cookie(opener, base, account))
    body = f"First delivery {secrets.token_hex(16)}\r\n".encode("ascii")
    message = f"From: {address}\r\nTo: {address}\r\nSubject: Local setup\r\n\r\n".encode("ascii") + body
    with smtplib.SMTP_SSL("127.0.0.1", ports["submission"], context=context,
                          local_hostname="localhost", timeout=10) as smtp:
        smtp.login(address, account["password"])
        if smtp.sendmail(address, [address], message):
            raise RuntimeError("Local submission refused")
    identity = verify_first_delivery(context, ports["imap"], account, body)
    return account, body, identity


def verify_first_delivery(context, port, account, body):
    with imaplib.IMAP4_SSL("127.0.0.1", port, ssl_context=context, timeout=10) as imap:
        imap.login(account["login"], account["password"])
        if imap.select("INBOX", readonly=True) != ("OK", [b"1"]):
            raise RuntimeError("Expected first delivery in INBOX")
        validity, = imap.response("UIDVALIDITY")[1]
        status, result = imap.uid("SEARCH", None, "ALL")
        if status != "OK" or len(result[0].split()) != 1:
            raise RuntimeError("Expected one message UID")
        uid, = result[0].split()
        if int(validity) < 1 or int(uid) < 1:
            raise RuntimeError("Invalid IMAP mailbox or message identity")
        status, parts = imap.uid("FETCH", uid, "(BODY.PEEK[TEXT])")
        if status != "OK" or not parts or not isinstance(parts[0], tuple) or parts[0][1] != body:
            raise RuntimeError("Delivered body did not match the submitted message")
        return int(validity), int(uid)
