"""Measure indexed mailbox searches and verify every matching UID across pages."""
import imaplib
import json
import urllib.request

from sampling import measure_operation


def mailbox_search(opener, base, context, account, cookie, imaps_port, count, sample_rss):
    folder = "SearchBenchmark"
    queries = (("orchard", 2), ("메일", 3), ("便", 5), ("来信", 7), ("來信", 11), ("お知らせ", 13))
    filler = b"An ordinary line of benchmark correspondence.\r\n" * 80
    with imaplib.IMAP4_SSL("127.0.0.1", imaps_port, ssl_context=context, timeout=30) as client:
        client.login(account["login"], account["password"])
        if client.create(folder)[0] != "OK":
            raise RuntimeError("Could not create benchmark mailbox")
        for uid in range(1, count + 1):
            tag = " ".join(term for term, divisor in queries if uid % divisor == 0)
            header = f"Subject: Note {uid}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n"
            message = header.encode() + filler + tag.encode() + b"\r\n"
            if client.append(folder, None, None, message)[0] != "OK":
                raise RuntimeError("Could not append benchmark message")

    headers = {"Cookie": cookie, "Content-Type": "application/json", "X-RMail-Request": "1"}
    with opener.open(urllib.request.Request(base + "mail/folders", headers=headers), timeout=10) as response:
        folder_id = next(row["id"] for row in json.load(response) if row["name"] == folder)
    route = base + f"mail/folders/{folder_id}/messages/search?limit=32"
    result = {"indexed_messages": count, "page_size": 32}
    for term, divisor in queries:
        expected = list(range(count - count % divisor, 0, -divisor))

        def search():
            found = []
            url = route
            while True:
                request = urllib.request.Request(url, json.dumps({"query": term}).encode(), headers)
                with opener.open(request, timeout=30) as response:
                    page = json.load(response)
                found.extend(row["uid"] for row in page["items"])
                if found != expected[:len(found)]:
                    raise RuntimeError("Unexpected search result order or membership")
                if page["next"] is None:
                    break
                if not page["items"] or page["next"] != found[-1]:
                    raise RuntimeError("Search cursor did not advance")
                url = route + f"&after={page['next']}"
            if found != expected:
                raise RuntimeError("Incomplete search results")

        result[term] = {"matches": len(expected), **measure_operation(search, sample_rss)}
    return result
