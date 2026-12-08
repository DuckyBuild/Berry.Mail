"""Transfer a known MIME attachment over loopback SMTP and IMAPS."""
import base64
import hashlib
import imaplib
import smtplib
from email.message import EmailMessage
from email.policy import SMTP

from sampling import measure_operation


def attachment_transfer(context, account, smtp_port, imaps_port, size_mib, sample_rss):
    payload = bytes(range(256)) * (4096 * size_mib)
    expected = hashlib.sha256(payload).hexdigest()
    message = EmailMessage(policy=SMTP)
    message["From"] = "source@benchmark.test"
    message["To"] = account["login"]
    message["Subject"] = "Attachment memory benchmark"
    message.set_content("Loopback delivery")
    message.add_attachment(payload, maintype="application", subtype="octet-stream",
                           filename="benchmark.bin", cte="base64")
    wire = message.as_bytes()

    with smtplib.SMTP("127.0.0.1", smtp_port, local_hostname="localhost", timeout=120) as sender:
        sender.starttls(context=context)
        def send():
            refused = sender.sendmail(message["From"], [account["login"]], wire)
            if refused:
                raise RuntimeError("Benchmark recipient refused")
        received = measure_operation(send, sample_rss)

    with imaplib.IMAP4_SSL("127.0.0.1", imaps_port, ssl_context=context, timeout=120) as mailbox:
        mailbox.login(account["login"], account["password"])
        if mailbox.select("INBOX", readonly=True) != ("OK", [b"1"]):
            raise RuntimeError("Expected one received benchmark message")
        def fetch():
            status, parts = mailbox.fetch("1", "(BODY.PEEK[2])")
            if status != "OK" or not parts or not isinstance(parts[0], tuple):
                raise RuntimeError("IMAP attachment fetch failed")
            content = base64.b64decode(b"".join(parts[0][1].splitlines()), validate=True)
            if hashlib.sha256(content).hexdigest() != expected:
                raise RuntimeError("Downloaded attachment digest mismatch")
        downloaded = measure_operation(fetch, sample_rss)

    return {"attachment_bytes": len(payload), "submitted_mime_bytes": len(wire),
            "verified_sha256": expected, "smtp_data": received, "imap_fetch": downloaded}
