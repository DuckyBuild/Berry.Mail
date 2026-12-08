"""Loopback-only compatibility checks using Python's standard mail clients."""
import base64
import quopri
import imaplib
import smtplib
import sqlite3
import socket
import ssl
import sys
import unicodedata

smtp, starttls, imaps = map(int, sys.argv[1:4])
ctx = ssl.create_default_context(cafile=sys.argv[4])
socket.setdefaulttimeout(8)
user = "one@example.org"
password = "test-password"
message = (b"From: Alice <alice@author.test>\r\n"
           b"Date: Thu, 3 Dec 2026 23:59:00 -1100\r\n"
           b"X-Note: ignored\r\nX-Note: =?UTF-8?B?7ZWc6riA?=\r\n"
           b"To: Team: Bob <bob@example.org>;\r\n"
           b"Subject: Hello\r\n world\r\n"
           b"Message-ID: <abc@example.net>\r\n\r\nOriginal text\r\n")


def ok(reply):
    assert reply[0] == "OK", reply
    return reply[1]


with imaplib.IMAP4("localhost", starttls) as reader:
    try:
        reader.login(user, password)
    except imaplib.IMAP4.error as e:
        assert "PRIVACYREQUIRED" in str(e), e
    else:
        raise AssertionError("Cleartext login accepted")
    reader.send(b"au1 UID EXPUNGE 1\r\n")
    assert reader.readline().startswith(b"au1 NO")
    reader.send(b"ns0 NAMESPACE\r\n")
    assert reader.readline().startswith(b"ns0 NO")
    ok(reader.starttls(ctx))
    ok(reader.login(user, password))
    assert b"CHILDREN" in ok(reader.capability())[0].split()
    assert b"UIDPLUS" in ok(reader.capability())[0].split()
    assert b"NAMESPACE" in ok(reader.capability())[0].split()
    assert ok(reader.namespace()) == [b'(("" "/")) NIL NIL']
    reader.send(b"ns1 NAMESPACE extra\r\n")
    assert reader.readline().startswith(b"ns1 BAD")
    assert b"QUOTA=RES-STORAGE" in ok(reader.capability())[0].split()
    roots, quotas = ok(reader.getquotaroot("INBOX"))
    assert roots == [b'"Inbox" ""'] and quotas == [b'"" (STORAGE 0 65536)']
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx) as owner, imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx) as peer:
        ok(owner.login("reader@shared.test", password))
        ok(peer.login("writer@shared.test", password))
        assert ok(owner.getquota('""')) == [b'"" (STORAGE 0 3)']
        ok(peer.append("Inbox", r"(\Deleted)", None, b"a" * 4096))
        assert ok(owner.getquotaroot("Inbox"))[1] == [b'"" (STORAGE 0 0)']
        status, details = owner.append("Inbox", None, None, b"x")
        assert status == "NO" and b"OVERQUOTA" in details[0]
        ok(peer.select("Inbox"))
        ok(peer.expunge())
        assert ok(owner.getquota('""')) == [b'"" (STORAGE 0 3)']
    assert reader.getquota("unknown")[0] == "NO"
    assert reader.setquota('""', "(STORAGE 99)")[0] == "NO"
    for operation in (reader.delete, reader.select):
        status, info = operation("UnknownFolder")
        assert status == "NO" and info[0].startswith(b"[NONEXISTENT]")
    assert reader.getquotaroot("UnknownFolder")[0] == "NO"
    limit_caps = [cap for cap in ok(reader.capability())[0].split() if cap.startswith(b"APPENDLIMIT=")]
    assert len(limit_caps) == 1
    upload_limit = int(limit_caps[0].split(b"=")[1])
    assert upload_limit == 25 * 1024 * 1024
    assert b"STATUS=SIZE" in ok(reader.capability())[0].split()
    fields = ok(reader.status("Inbox", "(MESSAGES appendlimit UIDVALIDITY APPENDLIMIT)"))[0]
    fields = fields.split(b"(", 1)[1].rstrip(b")").split()
    assert fields[::2] == [b"MESSAGES", b"APPENDLIMIT", b"UIDVALIDITY", b"APPENDLIMIT"], fields
    assert int(fields[1]) == 0 and int(fields[5]) > 0
    assert int(fields[3]) == int(fields[7]) == upload_limit
    reader.send(b"size STATUS {5}\r\n")
    assert reader.readline().startswith(b"+")
    reader.send(b"Inbox (APPENDLIMIT)\r\n")
    assert reader.readline().endswith(f"(APPENDLIMIT {upload_limit})\r\n".encode())
    assert reader.readline().startswith(b"size OK")
    assert reader.status("UnknownFolder", "(APPENDLIMIT)")[0] == "NO"
    assert b"LITERAL-" in ok(reader.capability())[0].split()
    reader.send(b"lit1 CREATE {7+}\r\nLitTest\r\n")
    assert reader.readline().startswith(b"lit1 OK")
    payload = message.ljust(4096, b"Z")
    reader.send(b"lit2 APPEND {7+}\r\nLitTest {4096+}\r\n" + payload + b"\r\n")
    assert reader.readline().startswith(b"lit2 OK [APPENDUID")
    status, info = reader.create("LitTest")
    assert status == "NO" and info[0].startswith(b"[ALREADYEXISTS]")
    ok(reader.select("LitTest"))
    reader.response("EXISTS")
    ok(reader.append("LitTest", None, None, message))
    assert reader.response("EXISTS")[1] == [b"2"]
    assert ok(reader.fetch("2", "(BODY.PEEK[])"))[0][1] == message
    reader.send(b"notify APPEND LitTest {4+}\r\ntest\r\n")
    assert reader.readline() == b"* 3 EXISTS\r\n"
    assert reader.readline().endswith(b" RECENT\r\n")
    assert reader.readline().startswith(b"notify OK [APPENDUID")
    assert ok(reader.fetch("3", "(BODY.PEEK[])"))[0][1] == b"test"
    for op in ("COPY", "MOVE"):
        status, info = reader.uid(op, "1", "UnknownFolder")
        assert status == "NO" and info[0].startswith(b"[TRYCREATE]")
    assert ok(reader.fetch("1", "(BODY.PEEK[])"))[0][1] == payload
    ok(reader.unselect())
    reader.send(b"lit3 APPEND UnknownFolder {4+}\r\ntest\r\nlit4 NOOP\r\n")
    assert reader.readline().startswith(b"lit3 NO [TRYCREATE]")
    assert reader.readline().startswith(b"lit4 OK")
    reader.send(b"lit5 UNKNOWN {10+}\r\nz LOGOUT\r\n\r\nlit6 NOOP\r\n")
    assert reader.readline().startswith(b"lit5 BAD")
    assert reader.readline().startswith(b"lit6 OK")
    reader.send(b"lit7 RENAME {7}\r\n")
    assert reader.readline().startswith(b"+")
    reader.send(b"LitTest {8+}\r\nLitTest2\r\n")
    assert reader.readline().startswith(b"lit7 OK")
    ok(reader.delete("LitTest2"))
    oversized = imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx)
    try:
        oversized.send(b"lim APPEND INBOX {4097+}\r\n")
        assert oversized.readline().startswith(b"* BYE [TOOBIG]")
    finally:
        oversized.shutdown()
    ok(reader.create("UploadChecks"))
    reader.send(f"lim1 APPEND UploadChecks {{{upload_limit + 1}}}\r\n".encode())
    assert reader.readline().startswith(b"lim1 NO [TOOBIG]")
    assert ok(reader.status("UploadChecks", "(MESSAGES)")) == [b'"UploadChecks" (MESSAGES 0)']
    reader.send(f"lim2 APPEND UploadChecks {{{upload_limit}}}\r\n".encode())
    assert reader.readline().startswith(b"+")
    header = b"Content-Type: application/octet-stream\r\n\r\n"
    reader.send(header)
    remaining = upload_limit - len(header)
    block = b"x" * 65536
    while remaining:
        count = min(remaining, len(block))
        reader.send(block[:count])
        remaining -= count
    reader.send(b"\r\n")
    assert reader.readline().startswith(b"lim2 OK [APPENDUID")
    ok(reader.select("UploadChecks"))
    assert f"RFC822.SIZE {upload_limit}".encode() in ok(reader.fetch("1", "(RFC822.SIZE)"))[0]
    ok(reader.unselect())
    ok(reader.delete("UploadChecks"))
    ok(reader.create("SearchUpdates"))
    ok(reader.append("SearchUpdates", None, None, message))
    ok(reader.select("SearchUpdates"))
    reader.response("EXISTS")
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx) as peer:
        ok(peer.login(user, password))
        ok(peer.append("SearchUpdates", None, None, message))
        assert ok(reader.uid("SEARCH", None, "ALL")) == [b"1 2"]
        assert reader.response("EXISTS")[1] == [b"2"]
        ok(peer.select("SearchUpdates"))
        ok(peer.store("1", "+FLAGS.SILENT", r"(\Deleted)"))
        ok(peer.expunge())
        assert ok(reader.search(None, "ALL")) == [b"2"]
        assert reader.response("EXPUNGE")[1] == [None]
        assert ok(reader.uid("SEARCH", None, "1")) == [b"2"]
        assert reader.response("EXPUNGE")[1] == [b"1"]
    ok(reader.unselect())
    ok(reader.delete("SearchUpdates"))
    ok(reader.create("UidLive"))
    ok(reader.create("UidCopies"))
    ok(reader.select("UidLive"))
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx) as peer:
        ok(peer.login(user, password))
        ok(peer.select("UidLive"))
        ok(peer.append("UidLive", None, None, message))
        assert ok(reader.uid("FETCH", "*", "(BODY.PEEK[])"))[0][1] == message
        ok(peer.append("UidLive", None, None, message))
        ok(reader.uid("STORE", "*", "+FLAGS.SILENT", r"(\Flagged)"))
        assert ok(peer.uid("SEARCH", None, "FLAGGED")) == [b"2"]
        ok(peer.append("UidLive", None, None, message))
        ok(reader.uid("COPY", "*", "UidCopies"))
        assert reader.response("COPYUID")[1][0].split()[1:] == [b"3", b"1"]
        ok(peer.append("UidLive", None, None, message))
        ok(reader.uid("MOVE", "*", "UidCopies"))
        assert reader.response("COPYUID")[1][0].split()[1:] == [b"4", b"2"]
        assert ok(peer.uid("SEARCH", None, "ALL")) == [b"1 2 3"]
    ok(reader.unselect())
    ok(reader.delete("UidLive"))
    ok(reader.delete("UidCopies"))
    ok(reader.create("CommitChecks"))
    ok(reader.append("CommitChecks", None, None, message))
    ok(reader.select("CommitChecks"))
    fail_recent_claim = """CREATE TRIGGER fail_recent_claim BEFORE UPDATE OF first_recent_uid ON mailboxes
                           WHEN OLD.name='CommitChecks' AND NEW.first_recent_uid=NEW.next_uid BEGIN SELECT RAISE(ABORT,'test snapshot failure'); END"""
    with sqlite3.connect(sys.argv[5]) as db:
        db.execute(fail_recent_claim)
        ok(reader.copy("1", "CommitChecks"))
        assert reader.response("COPYUID")[1][0].split()[1:] == [b"1", b"2"]
        status, _ = reader.noop()
        assert status == "NO"
        reader.send(b"commitmove MOVE 1 CommitChecks\r\n")
        assert b" 1 3] Moved" in reader.readline()
        assert reader.readline() == b"* 1 EXPUNGE\r\n"
        assert reader.readline() == b"* 0 RECENT\r\n"
        assert reader.readline().startswith(b"commitmove OK")
        db.execute("DROP TRIGGER fail_recent_claim")
    ok(reader.noop())
    assert reader.response("EXISTS")[1][-1] == b"2"
    assert ok(reader.uid("SEARCH", None, "ALL")) == [b"2 3"]
    ok(reader.store("1", "+FLAGS.SILENT", r"(\Deleted)"))
    with sqlite3.connect(sys.argv[5]) as db:
        db.execute(fail_recent_claim)
        ok(reader.append("CommitChecks", None, None, message))
        assert ok(reader.expunge()) == [b"1"]
        db.execute("DROP TRIGGER fail_recent_claim")
    ok(reader.noop())
    assert ok(reader.uid("SEARCH", None, "ALL")) == [b"3 4"]
    ok(reader.uid("STORE", "4", "+FLAGS.SILENT", r"(\Deleted)"))
    with sqlite3.connect(sys.argv[5]) as db:
        # Force a recent-watermark write only in the snapshot following the deletion.
        db.execute("""CREATE TRIGGER retry_recent AFTER DELETE ON entries BEGIN
                      UPDATE mailboxes SET first_recent_uid=1 WHERE id=OLD.mailbox; END""")
        db.execute(fail_recent_claim)
        ok(reader.uid("EXPUNGE", "3:4"))
        assert reader.response("EXPUNGE")[1] == [b"2"]
        db.execute("DROP TRIGGER fail_recent_claim")
        db.execute("DROP TRIGGER retry_recent")
    ok(reader.noop())
    assert ok(reader.uid("SEARCH", None, "ALL")) == [b"3"]
    ok(reader.unselect())
    ok(reader.delete("CommitChecks"))
    ok(reader.create("BatchFlags"))
    for _ in range(3):
        ok(reader.append("BatchFlags", None, None, message))
    ok(reader.select("BatchFlags"))
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx) as peer:
        ok(peer.login(user,password))
        ok(peer.select("BatchFlags"))
        ok(peer.uid("STORE","1","+FLAGS.SILENT",r"(\Flagged)"))
        ok(peer.uid("STORE","2","+FLAGS.SILENT",r"(\Deleted)"))
        ok(peer.expunge())
        # Sequence 2 vanished without an EXPUNGE notification to reader.
        # The surviving original sequence 3 must still identify UID 3.
        rows = ok(reader.store("1:3","+FLAGS",r"(\Seen)"))
        assert [row.split()[0] for row in rows] == [b"1",b"3"], rows
        assert b"\\Flagged" in rows[0] and all(b"\\Seen" in row for row in rows), rows
        assert ok(peer.uid("SEARCH",None,"SEEN")) == [b"1 3"]
        ok(reader.noop())
        assert reader.response("EXPUNGE")[1] == [b"2"]
        ok(peer.uid("STORE","3","+FLAGS.SILENT",r"(\Draft)"))
        rows = ok(reader.uid("STORE","1:3","-FLAGS.SILENT",r"(\Seen)"))
        assert len(rows)==1 and b"\\Draft" in rows[0] and b"UID 3" in rows[0], rows
        assert ok(peer.uid("SEARCH",None,"SEEN")) == [b""]
    ok(reader.unselect())
    ok(reader.delete("BatchFlags"))
    ok(reader.create("QuotaChecks"))
    quota_message = b"Subject: quota test\r\n\r\n" + b"x" * 2048
    ok(reader.append("QuotaChecks", r"(\Deleted)", None, quota_message))
    assert ok(reader.getquota('""')) == [b'"" (STORAGE 3 65536)']
    ok(reader.select("QuotaChecks"))
    ok(reader.expunge())
    assert ok(reader.getquota('""')) == [b'"" (STORAGE 0 65536)']
    ok(reader.unselect())
    reader.send(b"seq0 FETCH * FLAGS\r\n")
    # Select an empty mailbox before issuing the same request again.
    assert reader.readline().startswith(b"seq0 NO")
    ok(reader.select("QuotaChecks"))
    reader.send(b"seq1 FETCH * FLAGS\r\n")
    assert reader.readline().startswith(b"seq1 BAD")
    assert ok(reader.uid("SEARCH", None, "UID", "1:*")) == [b""]
    ok(reader.create("UidSource"))
    ok(reader.create("UidDestination"))
    for uid_number in range(1, 5):
        ok(reader.append("UidSource", None, None, message))
        validity, appended = reader.response("APPENDUID")[1][0].split()
        assert int(appended) == uid_number
    ok(reader.select("UidSource"))
    for command in (b"FETCH 1:5 FLAGS", b"STORE 5:1 +FLAGS (\\Seen)",
                    b"COPY 1,5 UidDestination", b"MOVE 1,5 UidDestination",
                    b"UID SEARCH OR ALL (NOT 5)"):
        reader.send(b"seq2 " + command + b"\r\n")
        assert reader.readline().startswith(b"seq2 BAD"), command
    assert ok(reader.search(None, "SEEN")) == [b""]
    assert ok(reader.status("UidDestination", "(MESSAGES)")) == [b'"UidDestination" (MESSAGES 0)']
    assert ok(reader.uid("SEARCH", None, "UID", "999:*")) == [b"4"]
    reader.send(b"ns2 namespace\r\n")
    assert reader.readline() == b'* NAMESPACE (("" "/")) NIL NIL\r\n'
    assert reader.readline().startswith(b"ns2 OK")
    assert reader.response("UIDVALIDITY")[1] == [validity]
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx) as peer:
        ok(peer.login(user, password))
        ok(peer.select("UidSource"))
        ok(peer.uid("STORE", "1:3", "+FLAGS.SILENT", r"(\Deleted)"))
    assert ok(reader.getquota('""')) == [f'"" (STORAGE {(4*len(message)+1023)//1024} 65536)'.encode()]
    assert ok(reader.status("UidSource", "(size DELETED DELETED-STORAGE SIZE)")) == [f'"UidSource" (SIZE {4*len(message)} DELETED 3 DELETED-STORAGE {3*len(message)} SIZE {4*len(message)})'.encode()]
    reader.send(b"badset UID EXPUNGE 02\r\n")
    assert reader.readline().startswith(b"badset BAD")
    ok(reader.uid("EXPUNGE", "2,4"))
    assert ok(reader.status("UidSource", "(DELETED DELETED-STORAGE)")) == [
        f'"UidSource" (DELETED 2 DELETED-STORAGE {2*len(message)})'.encode()
    ]
    assert ok(reader.getquota('""')) == [f'"" (STORAGE {(3*len(message)+1023)//1024} 65536)'.encode()]
    assert ok(reader.uid("SEARCH", None, "ALL")) == [b"1 3 4"]
    assert ok(reader.uid("SEARCH", None, "DELETED")) == [b"1 3"]
    ok(reader.uid("COPY", "1:4", "UidDestination"))
    destination_validity, before, after = reader.response("COPYUID")[1][0].split()
    assert (before, after) == (b"1,3:4", b"1:3")
    # MOVE supplies the UID mapping before the source sequence numbers disappear.
    reader.send(b"map1 UID MOVE 1,4 UidDestination\r\n")
    moved = reader.readline()
    assert moved.startswith(b"* OK [COPYUID " + destination_validity + b" 1,4 4:5]"), moved
    responses = []
    while True:
        line = reader.readline()
        if line.startswith(b"map1 "):
            assert line.startswith(b"map1 OK"), line
            break
        responses.append(line)
    assert sum(b" EXPUNGE" in line for line in responses) == 2
    ok(reader.select("UidDestination", readonly=True))
    assert reader.response("UIDVALIDITY")[1] == [destination_validity]
    reader.send(b"ro1 UID EXPUNGE *\r\n")
    assert reader.readline().startswith(b"ro1 NO")
    ok(reader.select("UidDestination"))
    ok(reader.uid("EXPUNGE", "1:*"))
    assert ok(reader.uid("SEARCH", None, "ALL")) == [b"3 5"]
    ok(reader.unselect())
    ok(reader.create("Dates"))
    ok(reader.create("ImportedDates"))
    dates = (b"04-Dec-2026 00:30:00 +0900", b"03-Dec-2026 23:45:00 -0330")
    for date in dates:
        ok(reader.append("Dates", None, '"' + date.decode() + '"', message))
    ok(reader.select("Dates"))
    assert ok(reader.uid("SEARCH", None, "ON", "04-Dec-2026")) == [b"1"]
    assert ok(reader.uid("SEARCH", None, "BEFORE", "04-Dec-2026")) == [b"2"]
    assert ok(reader.uid("SEARCH", None, "SINCE", "04-Dec-2026")) == [b"1"]
    ok(reader.uid("COPY", "1", "ImportedDates"))
    ok(reader.uid("MOVE", "2", "ImportedDates"))
    ok(reader.select("ImportedDates"))
    for index, date in enumerate(dates, 1):
        assert date in ok(reader.uid("FETCH", str(index), "(INTERNALDATE)"))[0]
    assert ok(reader.uid("SEARCH", None, "ON", "03-Dec-2026")) == [b"2"]
    ok(reader.unselect())
    assert ok(reader.list('""', '""')) == [br'(\Noselect) "/" ""']
    assert ok(reader.lsub('""', '""')) == [None]
    default_folders = [b"Archive", b"Drafts", b"Inbox", b"Sent", b"Spam", b"Trash"]
    assert ok(reader.lsub()) == [b'() "/" "' + name + b'"' for name in default_folders]
    for name in default_folders:
        ok(reader.unsubscribe(name.decode()))
    ok(reader.subscribe("INBOX"))
    assert ok(reader.lsub('""', '""')) == [None]
    for command in [reader.list, reader.lsub]:
        for reference, pattern in [('""', "INB*"), ('"iN"', "B%X")]:
            rows = ok(command(reference, pattern))
            assert len(rows) == 1 and rows[0].endswith(b'"/" "Inbox"'), rows
    ok(reader.unsubscribe("INBOX"))
    assert ok(reader.list('""', "iMPORTEDd*")) == [None]
    listing = ok(reader.list())
    for name,role in [(b"Spam",b"Junk"),(b"Drafts",b"Drafts"),(b"Sent",b"Sent"),
                      (b"Archive",b"Archive"),(b"Trash",b"Trash")]:
        assert b"(\\" + role + br' \HasNoChildren) "/" "' + name + b'"' in listing
    # A trailing hierarchy delimiter declares that the folder may have children.
    ok(reader.create("Projects/"))
    ok(reader.create("Projects/Active/"))
    assert ok(reader.select("Projects/Active"))[0] == b"0"
    ok(reader.unselect())
    assert reader.create("Projects/")[0] == "NO"
    assert reader.create("iNbOx/")[0] == "NO"
    ok(reader.subscribe("Projects/Active"))
    assert ok(reader.lsub('""', '%')) == [br'(\Noselect) "/" "Projects"']
    assert ok(reader.lsub('"Projects/"', '%')) == [br'() "/" "Projects/Active"']
    ok(reader.append("Projects/Active", None, None, message))
    assert reader.rename("Projects", "Projects")[0] == "NO"
    ok(reader.rename("Projects", "Current"))
    assert reader.delete("Projects/Active")[0] == "NO"
    assert reader.rename("Projects/Active", "Missing")[0] == "NO"
    assert ok(reader.select("Current/Active"))[0] == b"1"
    ok(reader.unselect())
    missing = [br'(\Noselect) "/" "Projects/Active"']
    assert ok(reader.lsub('""', "Projects/Active")) == missing
    assert ok(reader.list('""', "Projects/Active")) == [None]
    ok(reader.create("Projects/Active"))
    assert ok(reader.lsub('""', "Projects/Active")) == [br'() "/" "Projects/Active"']
    ok(reader.delete("Projects/Active"))
    assert ok(reader.lsub('""', "Projects/Active")) == missing
    ok(reader.unsubscribe("Projects/Active"))
    # A hierarchy-only parent can be renamed while a child remains selected.
    ok(reader.create("Implicit/Deep/Child"))
    ok(reader.create("Implicit/Other"))
    ok(reader.create("ImplicitSibling"))
    ok(reader.append("Implicit/Deep/Child", None, None, message))
    ok(reader.select("Implicit/Deep/Child"))
    validity = reader.response("UIDVALIDITY")[1]
    ok(reader.create("Occupied"))
    assert reader.rename("Implicit", "Occupied")[0] == "NO"
    ok(reader.create("Collision/Deep/Child"))
    assert reader.rename("Implicit", "Collision")[0] == "NO"
    assert reader.rename("Implicit", "Implicit/Below")[0] == "NO"
    ok(reader.rename("Implicit", "Renamed"))
    assert ok(reader.uid("fetch", "1", "(BODY.PEEK[])"))[0][1] == message
    ok(reader.unselect())
    assert ok(reader.list('""', "Implicit/*")) == [None]
    assert ok(reader.status("ImplicitSibling", "(MESSAGES)"))
    assert ok(reader.status("Renamed/Other", "(MESSAGES)"))
    assert ok(reader.list('""', "Renamed")) == [br'(\Noselect \HasChildren) "/" "Renamed"']
    assert ok(reader.select("Renamed/Deep/Child")) == [b"1"]
    assert reader.response("UIDVALIDITY")[1] == validity
    ok(reader.unselect())
    # A second client may rename the selected mailbox and reuse its old name.
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx) as editor:
        ok(editor.login(user, password))
        source, moved = "ConcurrentFolder", "RenamedFolder"
        replacement = b"Subject: Replacement folder\r\n\r\nDifferent contents\r\n"
        ok(editor.create(source))
        ok(editor.append(source, None, None, message))
        ok(reader.select(source))
        original_validity = reader.response("UIDVALIDITY")[1]
        ok(editor.rename(source, moved))
        ok(editor.create(source))
        ok(editor.append(source, None, None, replacement))
        assert ok(reader.uid("fetch", "1", "(BODY.PEEK[])"))[0][1] == message
        ok(editor.delete(moved))
        # Reusing the name and UID must never redirect a command from the stale selection.
        assert reader.uid("store", "1", "+FLAGS", r"(\Deleted)")[0] == "NO"
        assert ok(reader.select(source)) == [b"1"]
        assert reader.response("UIDVALIDITY")[1] != original_validity
        assert ok(reader.uid("fetch", "1", "(BODY.PEEK[])"))[0][1] == replacement
        assert ok(reader.uid("search", None, "DELETED")) == [b""]
        ok(reader.unselect())
        ok(editor.delete(source))
    # The reference is a literal path even when it contains wildcard characters.
    for prefix in ["P%Q", "P*Q", "PxQ"]:
        ok(reader.create(f'"{prefix}/Child"'))
        ok(reader.subscribe(f'"{prefix}/Child"'))
    for prefix in ["P%Q", "P*Q"]:
        for listing_command in [reader.list, reader.lsub]:
            rows = ok(listing_command(f'"{prefix}/"', "%"))
            assert len(rows) == 1 and rows[0].endswith(f'"{prefix}/Child"'.encode()), rows
    for prefix in ["P%Q", "P*Q", "PxQ"]:
        ok(reader.unsubscribe(f'"{prefix}/Child"'))
    ok(reader.create("Personal/Spam"))
    assert ok(reader.list('""', "Personal/Spam")) == [br'(\HasNoChildren) "/" "Personal/Spam"']
    assert ok(reader.list('""', "Personal")) == [br'(\Noselect \HasChildren) "/" "Personal"']
    ok(reader.create("Personal/Spam/Nested"))
    assert ok(reader.list('""', "Personal/%")) == [br'(\HasChildren) "/" "Personal/Spam"']
    ok(reader.delete("Personal/Spam/Nested"))
    assert ok(reader.list('""', "Personal/%")) == [br'(\HasNoChildren) "/" "Personal/Spam"']
    ok(reader.delete("Personal/Spam"))
    assert ok(reader.select())[0] == b"0"
    # IDLE was added to imaplib in Python 3.14. Exercise the wire on older versions.
    reader.send(b"id1 IDLE\r\n")
    assert reader.readline().startswith(b"+")
    with smtplib.SMTP("localhost", smtp, local_hostname="localhost", timeout=5) as sender:
        assert sender.sendmail("sender@example.net", [user], message) == {}
    assert reader.readline() == b"* 1 EXISTS\r\n"
    assert reader.readline() == b"* 1 RECENT\r\n"
    reader.send(b"DONE\r\n")
    assert reader.readline().startswith(b"id1 OK")
    uid = ok(reader.uid("SEARCH", None, "UNSEEN"))[0]
    assert uid.isdigit(), uid
    assert ok(reader.uid("SEARCH", None, "NEW"))[0] == uid
    assert ok(reader.uid("SEARCH", None, "OLD"))[0] == b""
    for criteria in [("FROM", "ALICE@"), ("TO", "Bob"), ("SUBJECT", '"hello world"'),
                     ("HEADER", "X-Note", '""'), ("SENTON", "3-Dec-2026"),
                     ("NOT", "SENTSINCE", "4-Dec-2026")]:
        assert ok(reader.uid("SEARCH", None, *criteria))[0] == uid, criteria
    reader.literal = "한글".encode()
    assert ok(reader.uid("SEARCH", "CHARSET", "UTF-8", "HEADER", "X-Note"))[0] == uid
    assert ok(reader.uid("SEARCH", None, "HEADER", "X-Missing", '""'))[0] == b""
    envelope = ok(reader.uid("FETCH", uid, "ALL"))[0]
    person = b'(("Alice" NIL "alice" "author.test"))'
    assert b'ENVELOPE ("Thu, 3 Dec 2026 23:59:00 -1100" "Hello world" ' + b" ".join([person] * 3) in envelope, envelope
    assert b'((NIL NIL "Team" NIL)("Bob" NIL "bob" "example.org")(NIL NIL NIL NIL))' in envelope
    assert b'"<abc@example.net>"' in envelope
    assert ok(reader.uid("SEARCH", None, "UNSEEN"))[0] == uid
    data = ok(reader.uid("FETCH", uid, "(FLAGS BODY.PEEK[])"))
    assert data[0][1].endswith(message), data
    ok(reader.uid("STORE", uid, "+FLAGS", "(\\Seen)"))
    assert ok(reader.uid("SEARCH", None, "RECENT"))[0] == uid
    assert ok(reader.uid("SEARCH", None, "NEW"))[0] == b""
    assert b"\\Recent" in ok(reader.uid("FETCH", uid, "(FLAGS)"))[0]
    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx) as other:
        ok(other.authenticate("PLAIN", lambda _: ("\0" + user + "\0" + password).encode()))
        assert ok(other.select(readonly=True))[0] == b"1"
        assert ok(other.uid("SEARCH", None, "RECENT"))[0] == b""
        assert ok(other.uid("SEARCH", None, "SEEN"))[0] == uid
        other.send(b"ro1 STORE 1 +FLAGS (\\Deleted)\r\n")
        assert other.readline().startswith(b"ro1 NO")
        other.send(b"invalid1 UNKNOWNCOMMAND\r\n")
        assert other.readline().startswith(b"invalid1 BAD")
        ok(other.create("Imported"))
        ok(other.subscribe("Imported"))
        assert any(b"Imported" in row for row in ok(reader.lsub())), "Subscription unavailable"
        ok(reader.unsubscribe("Imported"))
        assert ok(other.lsub()) == [None]
        ok(other.append("Imported", "(\\Seen)", None, message))
        assert b"RECENT 1" in ok(reader.status("Imported", "(RECENT)"))[0]
        ok(reader.select("Imported", readonly=True))
        assert ok(reader.search(None, "RECENT"))[0] == b"1"
        assert b"RECENT 1" in ok(other.status("Imported", "(RECENT)"))[0]
        ok(reader.select())
        assert ok(other.select("Imported"))[0] == b"1"
        assert ok(other.search(None, "RECENT"))[0] == b"1"
        data = ok(other.fetch("1", "(BODY.PEEK[]<0.7>)"))
        assert data[0][1] == message[:7], data
        ok(other.store("1", "+FLAGS", "(\\Deleted)"))
        ok(other.expunge())
        assert ok(other.search(None, "ALL"))[0] == b""

        ok(other.select())
        ok(other.store("1", "-FLAGS", "(\\Seen)"))
        assert ok(reader.uid("SEARCH", None, "UNSEEN"))[0] == uid
        changed_flags = reader.response("FETCH")[1]
        assert any(b"FLAGS (" in row and b"UID " + uid in row and b"\\Seen" not in row for row in changed_flags), changed_flags
        ok(other.store("1", "+FLAGS", r"(\Answered)"))
        # Metadata reads must not consume another session's flag update silently.
        observed = ok(reader.uid("FETCH", uid, "(RFC822.SIZE)"))
        assert len(observed) == 1 and b"FLAGS (" in observed[0] and b"\\Seen" not in observed[0], observed
        assert b"UID " + uid in observed[0]
        unchanged = ok(reader.uid("FETCH", uid, "(RFC822.SIZE)"))
        assert b"FLAGS (" not in unchanged[0]
        # A body read that sets Seen reports it with the UID in the same response.
        body_read = ok(reader.uid("FETCH", uid, "(BODY[]<0.7>)"))
        response = b" ".join(row[0] if isinstance(row, tuple) else row for row in body_read)
        assert response.count(b"1 (") == 1 and b"UID " + uid in response and b"\\Seen" in response, body_read
        ok(other.store("1", "+FLAGS", "(\\Flagged)"))
        silent = ok(reader.uid("STORE", uid, "+FLAGS.SILENT", "(\\Answered)"))
        assert b"UID " + uid in silent[0] and b"\\Flagged" in silent[0] and b"\\Answered" in silent[0], silent
        assert ok(reader.uid("STORE", uid, "-FLAGS.SILENT", "(\\Answered)")) == [None]
        reader.send(b"id2 IDLE\r\n")
        assert reader.readline().startswith(b"+")
        ok(other.store("1", "-FLAGS", "(\\Flagged)"))
        change = reader.readline()
        assert change.startswith(b"* 1 FETCH (FLAGS (") and b"UID " + uid + b")" in change, change
        assert b"\\Flagged" not in change and b"\\Seen" in change
        reader.send(b"DONE\r\n")
        assert reader.readline().startswith(b"id2 OK")
        ok(other.copy("1", "Imported"))
        ok(other.select("Imported"))
        assert ok(other.search(None, "ALL"))[0] == b"1"

    # Disconnect before APPEND's command terminator. No new entry may be visible.
    broken = imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx)
    ok(broken.login(user, password))
    broken.send(b"badappend APPEND Imported {4}\r\n")
    assert broken.readline().startswith(b"+")
    broken.send(b"mail")
    broken.shutdown()
    assert ok(reader.select("Imported"))[0] == b"1"

    ok(reader.create("Mime"))
    ok(reader.select("Mime"))
    attachment = b"YWJj" * 4097
    file_header = (b"Content-Type: application/octet-stream\r\n"
                   b"Content-Disposition: attachment; filename=payload.bin\r\n"
                   b"Content-Transfer-Encoding: base64\r\n\r\n")
    inner_headers = b"From: author@example.net\r\nSubject: Forwarded\r\nX_Test: custom\r\nX(Ref): tag\r\n\r\n"
    source = (b"MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=outer\r\n\r\npreamble\r\n"
              b"--outer\r\nContent-Type: multipart/alternative; boundary=inner\r\n\r\n"
              b"--inner\r\nContent-Type: text/plain\r\n\r\nplain\r\n--innerX\r\n"
              b"--inner\r\nContent-Type: text/html\r\n\r\n<b>hi</b>\r\n--inner--\r\n"
              b"--outer\r\n" + file_header + attachment +
              b"\r\n--outer \t\r\nContent-Type: message/rfc822\r\n\r\n" + inner_headers +
              b"nested text\r\n--outer--\r\nepilogue\r\n")
    ok(reader.append("Mime", None, None, source))
    ok(reader.noop())
    data = ok(reader.fetch("1", "(BODYSTRUCTURE)"))[0]
    for expected in [b'BODYSTRUCTURE ((("TEXT" "PLAIN"', b'"ALTERNATIVE"', b'"BASE64" 16388',
                     b'("ATTACHMENT" ("FILENAME" "payload.bin"))', b'"MESSAGE" "RFC822"', b'"MIXED"']:
        assert expected in data, (expected, data)
    assert b"payload.bin" not in ok(reader.fetch("1", "FULL"))[0]
    for section, expected in [
        ("1.1", b"plain\r\n--innerX"), ("1.2", b"<b>hi</b>"),
        ("2.MIME", file_header), ("2", attachment), ("3.HEADER", inner_headers),
        ("3.HEADER.FIELDS (SUBJECT)", b"Subject: Forwarded\r\n\r\n"),
        ('3.HEADER.FIELDS (x_test "x(ref)")', b"X_Test: custom\r\nX(Ref): tag\r\n\r\n"),
        ('3.HEADER.FIELDS.NOT (from subject "x(ref)")', b"X_Test: custom\r\n\r\n"),
        ("3.TEXT", b"nested text"), ("3.1", b"nested text")]:
        label, body = ok(reader.fetch("1", "(BODY.PEEK[" + section + "])"))[0]
        assert ("BODY[" + section.upper() + "]").encode() in label, label
        assert body == expected
    assert ok(reader.fetch("1", "(BODY.PEEK[2]<8191.9>)"))[0][1] == attachment[8191:8200]
    assert b"BODY[4] NIL" in ok(reader.fetch("1", "(BODY.PEEK[4])"))[0]
    assert ok(reader.search(None, "UNSEEN"))[0] == b"1"
    ok(reader.fetch("1", "(BODY[1.1])"))
    assert ok(reader.search(None, "SEEN"))[0] == b"1"

    ok(reader.create("Search"))
    ok(reader.select("Search"))
    # Force both the text matcher and a UTF-8 character across reader chunk boundaries.
    plain = b"a" * 8187 + "Edge한글Boundary".encode() + b"x" * 18000 + " 来信 收件匣 €25".encode()
    encoded = base64.encodebytes("감사합니다".encode("euc-kr")).replace(b"\n", b"\r\n")
    quoted = quopri.encodestring("日本語".encode("iso2022_jp"))
    sample = (
        b"Subject: HeaderOnly\r\nContent-Type: multipart/mixed; boundary=search\r\n\r\n"
        b"--search\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n" + plain +
        b"\r\n--search\r\nContent-Type: text/plain; charset=euc-kr\r\nContent-Transfer-Encoding: base64\r\n\r\n" + encoded +
        b"\r\n--search\r\nContent-Type: text/plain; charset=iso-2022-jp\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n" + quoted +
        b"\r\n--search\r\nContent-Type: application/octet-stream\r\n\r\nBinaryOnly"
        b"\r\n--search\r\nContent-Type: message/rfc822\r\n\r\nSubject: InnerSubject\r\n\r\nembedded body"
        b"\r\n--search--\r\n")
    decomposed = unicodedata.normalize("NFD", "자료 Café").encode()
    encoded_name = b"=?UTF-8?B?" + base64.b64encode(decomposed) + b"?="
    sample = b"From: " + encoded_name + b" <sender(comment)@example.org>\r\nX-Label: " + encoded_name + b"\r\n" + sample
    sample = (b"To: " + encoded_name + b" <reader(comment)@example.org>\r\n"
              b"Cc: Team: Name <copy(comment)@example.org>;\r\n"
              b'Bcc: "Support \\"West\\"" <blind(comment)@example.org>\r\n' + sample)
    sample = sample.replace(b"Subject: HeaderOnly", b"Subject: HeaderOnly " + encoded_name, 1)
    ok(reader.append("Search", None, None, sample))
    for key, term in [("FROM", "sender@example.org"), ("TO", "READER@example.org"), ("TO", "자료 café"),
                      ("CC", "copy@example.org"), ("BCC", 'Support "West"'),
                      ("BCC", "blind@example.org")]:
        reader.literal = term.encode()
        assert ok(reader.uid("SEARCH", "CHARSET", "UTF-8", key))[0] == b"1", (key, term)
    reader.literal = b"reader@example.org"
    assert ok(reader.uid("SEARCH", "CHARSET", "UTF-8", "HEADER", "To"))[0] == b""
    for keys in [("FROM",), ("SUBJECT",), ("HEADER", "X-Label"), ("TEXT",)]:
        for term in ["자료 café", unicodedata.normalize("NFD", "자료 CAFÉ")]:
            reader.literal = term.encode()
            assert ok(reader.uid("SEARCH", "CHARSET", "UTF-8", *keys))[0] == b"1"

    for charset, key, term in [("euc-kr", "BODY", "감사합니다"), ("Shift_JIS", "BODY", "日本語"),
                               ("EUC-JP", "BODY", "日本語"), ("ISO-2022-JP", "TEXT", "日本語"),
                               ("ISO-8859-1", "SUBJECT", "café"), ("cp1252", "BODY", "€25"),
                               ("GBK", "BODY", "来信"), ("GB2312", "TEXT", "来信"),
                               ("GB18030", "TEXT", "来信"), ("Big5", "BODY", "收件匣")]:
        reader.literal = term.encode(charset)
        assert ok(reader.uid("SEARCH", "CHARSET", charset, "OR", "DELETED", key))[0] == b"1"
    reader.literal = b"\x8025"
    assert ok(reader.search("latin1", "BODY"))[0] == b""
    reader.literal = "別的信件".encode("big5")
    assert ok(reader.search("Big5", "BODY"))[0] == b""
    reader.literal = "자료".encode("euc-kr")
    assert ok(reader.search("EUC-KR", "NOT", "DELETED", "HEADER", "X-Label"))[0] == b"1"
    for label in ["US-ASCII", "ASCII", "ANSI_X3.4-1968", "iso-ir-6", "csASCII"]:
        assert ok(reader.search(label, "SUBJECT", "HeaderOnly")) == [b"1"]
    # A syntactically valid UTF-8 literal still cannot represent a US-ASCII search term.
    for prefix in [b"SEARCH", b"UID SEARCH CHARSET US-ASCII", b"SEARCH CHARSET ASCII"]:
        reader.send(b"ascii1 " + prefix + b" OR ALL SUBJECT {2+}\r\n" + "é".encode() + b"\r\n")
        assert reader.readline().startswith(b"ascii1 BAD")
    reader.literal = "é".encode()
    assert ok(reader.search("UTF-8", "SUBJECT")) == [b"1"]
    reader.send(b"broken SEARCH CHARSET EUC-KR BODY {1+}\r\n\xb0\r\n")
    assert reader.readline().startswith(b"broken BAD")
    reader.send(b"badjp SEARCH CHARSET ISO-2022-JP BODY {2+}\r\n\x1b$\r\n")
    assert reader.readline().startswith(b"badjp BAD")
    result, details = reader.search("unknown-charset", "ALL")
    assert result == "NO" and b"BADCHARSET" in details[0] and b"GB18030" in details[0]

    ok(reader.noop())
    for key, term, expected in [
        ("BODY", "edge한글boundary", b"1"), ("BODY", "감사합니다", b"1"),
        ("BODY", "日本語", b"1"), ("TEXT", "subject: headerONLY", b"1"),
        ("BODY", "HeaderOnly", b""), ("BODY", "InnerSubject", b"1"),
        ("TEXT", "BinaryOnly", b""), ("BODY", "embedded body", b"1"),
    ]:
        reader.literal = term.encode()
        assert ok(reader.uid("SEARCH", "CHARSET", "UTF-8", key))[0] == expected, (key, term)
    assert ok(reader.search(None, "OR", "BODY", "missing", "TEXT", "headeronly", "NOT", "BODY", "binaryonly"))[0] == b"1"
    assert ok(reader.search(None, "UNSEEN"))[0] == b"1"

    ok(reader.append("Search", None, None,
        b"Subject: Partial message\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n"
        b"--x\r\nContent-Type: text/plain; charset=x-unknown\r\n\r\nUnknownCharsetBody\r\n"
        b"--x\r\nContent-Type: text/plain\r\nContent-Transfer-Encoding: x-unknown\r\n\r\nUnknownEncodedBody\r\n"
        b"--x\r\nContent-Type: text/plain\r\n\r\nReadableSibling\r\n--x--\r\n"))
    for key, term, expected in [
        ("BODY", "ReadableSibling", b"2"), ("TEXT", "Partial message", b"2"),
        ("BODY", "UnknownCharsetBody", b""), ("BODY", "UnknownEncodedBody", b""),
        ("TEXT", "HeaderOnly", b"1"),
    ]:
        reader.literal = term.encode()
        assert ok(reader.uid("SEARCH", "CHARSET", "UTF-8", key))[0] == expected

    with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx) as outsider:
        ok(outsider.login("one@example.net", password))
        assert ok(outsider.getquota('""')) == [b'"" ()']
        status, details = outsider.select("Current/Active")
        assert status == "NO" and details[0].startswith(b"[NONEXISTENT]")
        ok(outsider.create("Search"))
        ok(outsider.append("Search", None, None, b"Subject: other\r\n\r\nother tenant"))
        ok(outsider.select("Search"))
        assert ok(outsider.uid("SEARCH", None, "TEXT", "HeaderOnly"))[0] == b""
        assert ok(outsider.uid("SEARCH", None, "BODY", "tenant"))[0] == b"1"
        assert ok(reader.uid("SEARCH", None, "BODY", "tenant"))[0] == b""

        account = "one@example.net"
        ok(outsider.create("Inbox/Child"))
        ok(outsider.subscribe("Inbox/Child"))
        ok(outsider.append("INBOX", r"(\Flagged)", None, message))
        with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx) as observer:
            ok(observer.login(account, password))
            assert ok(observer.select("INBOX", readonly=True))[0] == b"1"
            validity = observer.response("UIDVALIDITY")[1]
            old_uid = int(ok(observer.uid("SEARCH", None, "ALL"))[0])
            assert outsider.rename("INBOX", "Search")[0] == "NO"
            ok(outsider.rename("INBOX", "Filed"))
            ok(observer.noop())
            assert observer.response("EXPUNGE")[1] == [b"1"]
            assert ok(observer.uid("SEARCH", None, "ALL"))[0] == b""
            assert ok(outsider.select("Filed"))[0] == b"1"
            assert ok(outsider.search(None, "FLAGGED"))[0] == b"1"
            assert ok(outsider.fetch("1", "(BODY.PEEK[])"))[0][1] == message
            assert ok(outsider.select("Inbox/Child"))[0] == b"0"
            assert any(b"Inbox/Child" in row for row in ok(outsider.lsub()))
            with smtplib.SMTP("localhost", smtp, local_hostname="localhost", timeout=5) as sender:
                assert sender.sendmail("sender@example.org", [account], message) == {}
            assert ok(observer.select("INBOX", readonly=True))[0] == b"1"
            assert observer.response("UIDVALIDITY")[1] == validity
            assert int(ok(observer.uid("SEARCH", None, "ALL"))[0]) > old_uid

    # Unrelated originals beyond the header parsing limit cannot prevent a search
    # whose answer for those messages is already known from mailbox flags.
    ok(reader.create("Filtered"))
    ok(reader.select("Filtered"))
    ok(reader.append("Filtered", None, None, b"X-Padding: x\r\n" * 24000 + b"\r\n"))
    ok(reader.append("Filtered", r"(\Flagged)", None, b"Subject: wanted\r\n\r\n"))
    ok(reader.noop())
    for keys, expected in [
        (("SUBJECT", "wanted", "FLAGGED"), b"2"),
        (("OR", "SUBJECT", "wanted", "UNFLAGGED"), b"1 2"),
        (("NOT", "(SUBJECT wanted FLAGGED)"), b"1"),
    ]:
        assert ok(reader.uid("SEARCH", None, *keys))[0] == expected

with imaplib.IMAP4_SSL("localhost", imaps, ssl_context=ctx) as reader:
    ok(reader.login(user, password))
    ok(reader.create("UidBoundary"))
    with sqlite3.connect(sys.argv[5]) as db:
        assert db.execute("UPDATE mailboxes SET next_uid=? WHERE name=?", (4294967295, "UidBoundary")).rowcount == 1
    ok(reader.append("UidBoundary", None, None, message))
    assert reader.append("UidBoundary", None, None, message)[0] == "NO"
    assert ok(reader.select("UidBoundary")) == [b"1"]
    assert reader.response("UIDNEXT")[1] == [None]
    assert ok(reader.uid("FETCH", "4294967295", "(BODY.PEEK[])"))[0][1] == message
    assert reader.status("UidBoundary", "(UIDNEXT)")[0] == "NO"
    ok(reader.uid("COPY", "4294967295", "Trash"))
    ok(reader.unselect())
    assert ok(reader.select("UidBoundary")) == [b"1"]
    assert reader.response("RECENT")[1] == [b"0"]

# Strict TLS consumers distinguish close_notify from an unexpected TCP EOF.
with socket.create_connection(("localhost", imaps), timeout=5) as tcp:
    with ctx.wrap_socket(tcp, server_hostname="localhost", suppress_ragged_eofs=False) as secure:
        with secure.makefile("rb") as stream:
            assert stream.readline().startswith(b"* OK")
            secure.sendall(b"end LOGOUT\r\n")
            assert stream.readline().startswith(b"* BYE")
            assert stream.readline().startswith(b"end OK")
            assert stream.read(1) == b""
