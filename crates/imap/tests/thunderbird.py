"""Verify Thunderbird submission, IMAPS body sync and flags in a disposable profile."""
from contextlib import closing
from email import policy
from email.message import EmailMessage
from email.parser import BytesParser
from email.utils import formatdate
import base64
import imaplib
import mailbox
import os
from pathlib import Path
import ssl
import subprocess
import sys
import tempfile
import uuid

smtp, imap, imaps = map(int, sys.argv[1:4])
starttls = "--starttls" in sys.argv[5:]
cert = Path(sys.argv[4])
client = os.environ.get("RMAIL_THUNDERBIRD", "thunderbird")
user = "one@example.org"
marker = uuid.uuid4().hex
with tempfile.TemporaryDirectory() as tmp:
    profile = Path(tmp)
    # Use a profile-local trust database and disable macOS Contacts integration.
    (profile / "user.js").write_text(
        'user_pref("ldap_2.servers.osx.dirType", -1);\n'
        'user_pref("security.nocertdb", false);\n'
        'user_pref("mail.compose.autosave", true);\n'
        'user_pref("mail.compose.autosaveinterval", 1);\n'
    )
    message = EmailMessage(policy=policy.SMTP)
    message["From"] = user
    message["To"] = user
    message["Date"] = formatdate(usegmt=True)
    message["Subject"] = "IMAPS sync · 동기화"
    message["Message-ID"] = f"<{marker}@example.org>"
    message.set_content(f"Offline body {marker}")
    attachment = bytes(range(256)) + uuid.uuid4().bytes
    message.add_attachment(attachment, maintype="application", subtype="octet-stream",
                           filename="첨부.bin")
    (profile / "submit.eml").write_bytes(message.as_bytes())
    (profile / "compose.bin").write_bytes(attachment)
    draft = EmailMessage(policy=policy.SMTP)
    draft["From"] = user
    draft["To"] = user
    draft["Subject"] = "작성 중 · Thunderbird"
    draft["Message-ID"] = f"<draft-{marker}@example.org>"
    draft.set_content(f"Unsent note {marker}")
    (profile / "draft-first.eml").write_bytes(draft.as_bytes())
    draft.replace_header("Subject", "수정한 초안 · Thunderbird")
    draft.set_content(f"Revised note {marker}")
    draft.add_attachment(attachment, maintype="application", subtype="octet-stream", filename="자료.bin")
    (profile / "draft.eml").write_bytes(draft.as_bytes())
    env = {
        **os.environ,
        "XPCSHELL_TESTING_MODULES_URI": Path(__file__).resolve().parent.as_uri() + "/",
        "RMAIL_TEST_CA": str(cert),
        "RMAIL_TEST_SUBMISSION": str(smtp),
        "RMAIL_TEST_IMAP": str(imap if starttls else imaps),
        "RMAIL_TEST_TLS": "starttls" if starttls else "implicit",
        "RMAIL_TEST_MESSAGE_ID": marker + "@example.org",
    }
    subprocess.run([client, "--headless", "--no-remote", "--profile", tmp,
                    "--backgroundtask", "rmail_imaps"], check=True, timeout=120, env=env, stdout=sys.stderr)
    parser = BytesParser(policy=policy.default)
    with closing(mailbox.mbox(profile / "imap-store" / "INBOX", factory=parser.parse, create=False)) as offline:
        assert len(offline) == 1
        downloaded = next(iter(offline))
        assert downloaded["Message-ID"] == message["Message-ID"]
        assert downloaded.get_body().get_content().strip() == f"Offline body {marker}"
        saved_attachment, = downloaded.iter_attachments()
        assert saved_attachment.get_filename() == "첨부.bin"
        assert saved_attachment.get_payload(decode=True) == attachment

    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ssl.create_default_context(cafile=str(cert)),
                           timeout=5) as observer:
        assert observer.login(user, "test-password")[0] == "OK"
        assert observer.select(readonly=True) == ("OK", [b"1"])
        assert observer.uid("SEARCH", None, "SEEN") == ("OK", [b"1"])
        def shifted(text):
            encoded = base64.b64encode(text.encode("utf-16-be")).decode("ascii")
            return "&" + encoded.rstrip("=").replace("/", ",") + "-"
        folder = '"' + shifted("받은") + " " + shifted("자료") + " &- " + shifted("기록") + '"'
        assert observer.select(folder, readonly=True) == ("OK", [b"1"])
        assert observer.uid("SEARCH", None, "HEADER", "Message-ID", message["Message-ID"]) == ("OK", [b"1"])
        assert observer.select("Archive", readonly=True) == ("OK", [b"0"])
        assert observer.select("Trash", readonly=True) == ("OK", [b"1"])
        assert observer.uid("SEARCH", None, "HEADER", "Message-ID", message["Message-ID"]) == ("OK", [b"1"])

        assert observer.select("Drafts", readonly=True)[0] == "OK"
        assert len(observer.uid("SEARCH", None, "UNDELETED")[1][0].split()) == 2
        status, matches = observer.uid("SEARCH", None, "UNDELETED", "DRAFT", "HEADER",
                                       "Message-ID", draft["Message-ID"])
        assert status == "OK" and len(matches[0].split()) == 1, matches
        status, response = observer.uid("FETCH", matches[0], "(BODY.PEEK[])")
        assert status == "OK"
        stored = parser.parsebytes(response[0][1])
        assert stored["Subject"] == draft["Subject"]
        assert stored.get_body().get_content().strip() == f"Revised note {marker}"
        part, = stored.iter_attachments()
        assert part.get_filename() == "자료.bin"
        assert part.get_payload(decode=True) == attachment

        ids = observer.uid("SEARCH", None, "UNDELETED", "DRAFT")[1][0].split()
        compose_uid, = [uid for uid in ids if uid != matches[0]]
        status, response = observer.uid("FETCH", compose_uid, "(BODY.PEEK[])")
        assert status == "OK"
        saved = parser.parsebytes(response[0][1])
        assert saved["Subject"] == "자동 저장 " + marker + "@example.org", saved["Subject"]
        assert saved.get_body().get_content().strip() == "Updated compose body " + marker + "@example.org"
        compose_part, = saved.iter_attachments()
        assert compose_part.get_filename() == "작성자료.bin"
        assert compose_part.get_payload(decode=True) == attachment
