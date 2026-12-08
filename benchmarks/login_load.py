"""Measure coordinated HTTPS sign-ins against accounts on a disposable loopback server."""
import collections
import contextlib
import concurrent.futures
import http.client
import imaplib
import json
import smtplib
import secrets
import threading
import urllib.parse
import urllib.request

from sampling import sample_until


def provisioning_request(opener, base, route, data, status, cookie=None, method="POST"):
    headers = {"Content-Type": "application/json", "X-RMail-Request": "1"}
    if cookie:
        headers["Cookie"] = cookie
    request = urllib.request.Request(base + route, json.dumps(data).encode(), headers, method=method)
    with opener.open(request, timeout=10) as response:
        if response.status != status:
            raise RuntimeError(f"Provisioning {route} returned {response.status}")
        body = response.read()
        return json.loads(body) if body else None


def create_admin_session(opener, base):
    credentials = {"login": "benchmark", "password": secrets.token_urlsafe(32)}
    provisioning_request(opener, base, "setup", credentials, 201)
    return session_cookie(opener, base, credentials)


def create_domain(opener, base, cookie):
    return provisioning_request(opener, base, "domains", {"name": "benchmark.test"}, 201, cookie)["id"]


def create_accounts(opener, base, cookie, count, domain=None):
    if domain is None:
        domain = create_domain(opener, base, cookie)
    accounts = []
    for i in range(count):
        local = f"user{i}"
        password = secrets.token_urlsafe(32)
        provisioning_request(opener, base, f"domains/{domain}/accounts",
                             {"local": local, "password": password}, 201, cookie)
        accounts.append({"login": f"{local}@benchmark.test", "password": password})
    return accounts


def session_cookie(opener, base, account):
    request = urllib.request.Request(base + "session", json.dumps(account).encode(),
                                     {"Content-Type": "application/json", "X-RMail-Request": "1"})
    with opener.open(request, timeout=10) as response:
        return response.headers["Set-Cookie"].split(";", 1)[0]


def mail_ports(opener, base, cookie):
    request = urllib.request.Request(base + "mail/client-settings", headers={"Cookie": cookie})
    with opener.open(request, timeout=5) as response:
        settings = json.load(response)
    return {kind: next(row["port"] for row in settings[kind] if row["implicit_tls"])
            for kind in ("imap", "submission")}


def https_login(address, context, account, gate):
    connection = http.client.HTTPSConnection(address.hostname, address.port, context=context, timeout=10)
    with contextlib.closing(connection):
        connection.connect()
        gate.wait()
        connection.request("POST", address.path + "session", json.dumps(account),
                           {"Content-Type": "application/json", "X-RMail-Request": "1"})
        response = connection.getresponse()
        body = response.read()
        if response.status == 204 and response.getheader("Set-Cookie"):
            return "authenticated"
        if response.status in (429, 503):
            reason = json.loads(body)["error"]
            if (response.status, reason) in ((429, "login_throttled"), (503, "busy")):
                return reason
        raise RuntimeError(f"Unexpected login response: {response.status}")


def imaps_login(port, context, account, gate):
    with imaplib.IMAP4_SSL("127.0.0.1", port, ssl_context=context, timeout=10) as client:
        gate.wait()
        try:
            client.login(account["login"], account["password"])
        except imaplib.IMAP4.error as error:
            if "[UNAVAILABLE]" in str(error):
                return "login_throttled"
            raise
        return "authenticated"


def submission_login(port, context, account, gate):
    with smtplib.SMTP_SSL("127.0.0.1", port, context=context, local_hostname="localhost", timeout=10) as client:
        client.ehlo()
        gate.wait()
        try:
            client.login(account["login"], account["password"])
        except smtplib.SMTPAuthenticationError as error:
            if error.smtp_code == 454:
                return "login_throttled"
            raise
        return "authenticated"


def burst(base, context, accounts, sample_rss, ports=None):
    address = urllib.parse.urlsplit(base)
    gate = threading.Barrier(len(accounts) + 1, timeout=15)
    protocols = ("https", "imap", "submission") if ports else ("https",)

    def login(index, credentials):
        protocol = protocols[index % len(protocols)]
        try:
            if protocol == "imap":
                return imaps_login(ports["imap"], context, credentials, gate)
            if protocol == "submission":
                return submission_login(ports["submission"], context, credentials, gate)
            return https_login(address, context, credentials, gate)
        except Exception:
            gate.abort()
            raise

    with concurrent.futures.ThreadPoolExecutor(max_workers=len(accounts)) as pool:
        futures = [pool.submit(login, i, account) for i, account in enumerate(accounts)]
        gate.wait()
        readings = sample_until(lambda: all(f.done() for f in futures), sample_rss)
        outcomes = collections.Counter(f.result() for f in futures)
    if not outcomes["authenticated"]:
        raise RuntimeError("No successful login in burst")
    return {"clients": len(accounts), "protocols": protocols, "outcomes": dict(outcomes),
            **readings}
