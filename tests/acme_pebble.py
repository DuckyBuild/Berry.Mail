"""Exercise real ACME issuance and renewal against loopback-only Pebble services."""
import http.client
import imaplib
import smtplib
import argparse
from contextlib import ExitStack, closing
import json
import os
from pathlib import Path
import socket
import ssl
import urllib.request
import subprocess
import sys
import tempfile
import time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("pebble_source", type=Path, help="Pebble source tree containing test/certs")
parser.add_argument("--pebble", default="pebble")
parser.add_argument("--dns", default="pebble-challtestsrv")
parser.add_argument("--dns-hook", action="store_true", help="exercise DNS-01 through a local test adapter")
parser.add_argument("--release", action="store_true", help="use the release build for both checks")
args = parser.parse_args()
profile = ["--release"] if args.release else []
source = args.pebble_source.resolve()
root = Path(__file__).resolve().parents[1]

def launch(command, log, stack, **options):
    process = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT, **options)
    def stop():
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
    stack.callback(stop)
    return process

def ready(process, port):
    for _ in range(100):
        if process.poll() is not None:
            raise RuntimeError("Pebble service exited before listening")
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=.2):
                return
        except OSError:
            time.sleep(.05)
    raise RuntimeError("Pebble service did not start")

with tempfile.TemporaryDirectory() as tmp, ExitStack() as services:
    with ExitStack() as reserved:
        ports = []
        for _ in range(5):
            sock = reserved.enter_context(closing(socket.socket()))
            sock.bind(("127.0.0.1", 0))
            ports.append(sock.getsockname()[1])
    ca, management, challenge, dns, dns_admin = ports
    addr = lambda port: f"127.0.0.1:{port}"
    config = json.loads((source/"test/config/pebble-config.json").read_text())
    config["pebble"].update(listenAddress=addr(ca), managementListenAddress=addr(management),
                            httpPort=challenge, retryAfter={"authz":1,"order":1})
    path = Path(tmp)/"config.json"
    path.write_text(json.dumps(config))
    with tempfile.TemporaryFile(mode="w+") as log:
        try:
            resolver = launch([args.dns, "-dns01", addr(dns), "-management", addr(dns_admin),
                               "-http01=", "-https01=", "-doh=", "-tlsalpn01=", "-defaultIPv6="],log,services)
            ready(resolver,dns_admin)
            authority = launch([args.pebble, "-config", str(path), "-dnsserver", addr(dns)],
                               log,services,cwd=source,env={**os.environ,"PEBBLE_VA_NOSLEEP":"1"})
            ready(authority,ca)
            store = Path(tmp)/"mailstore"
            hook_env = {}
            validation_args = ["--acme-http-listen",addr(challenge)]
            if args.dns_hook:
                hook = Path(tmp)/"dns-hook"
                hook.write_text(f"#!{sys.executable}\n" + """import json, os, re, sys, urllib.request
action, name, value = sys.argv[1:]
assert name.endswith('.rmail.test.') and re.fullmatch('[A-Za-z0-9_-]{43}',value)
api = {'present':'set-txt','cleanup':'clear-txt'}[action]
endpoint = os.environ['RMAIL_PEBBLE_DNS']
with urllib.request.urlopen(endpoint+'/'+api,json.dumps({'host':name,'value':value}).encode(),timeout=3) as response:
    assert response.status==200
with open(os.environ['RMAIL_HOOK_LOG'],'a') as f:
    print(action,name,value,file=f)
""")
                hook.chmod(0o700)
                hook_env = {"RMAIL_TEST_DNS_HOOK":str(hook),"RMAIL_PEBBLE_DNS":"http://"+addr(dns_admin),
                            "RMAIL_HOOK_LOG":str(Path(tmp)/"hook.log")}
                validation_args = ["--acme-dns-hook",str(hook)]
            subprocess.run(["cargo","test",*profile,"--locked","-p","mailserver","--bin","mailserver",
                            "acme::tests::pebble_issues_restarts_and_renews","--","--ignored","--exact"],
                           check=True,cwd=root,timeout=300,env={**os.environ,**hook_env,
                           "RMAIL_TEST_ACME_DIRECTORY":f"https://localhost:{ca}/dir",
                           "RMAIL_TEST_ACME_ROOT":str(source/"test/certs/pebble.minica.pem"),
                           "RMAIL_TEST_HTTP01":addr(challenge),"RMAIL_TEST_ISSUED_STORE":str(store)})

            if args.dns_hook:
                calls = Path(hook_env["RMAIL_HOOK_LOG"]).read_text().splitlines()
                created = sorted(line.split(" ",1)[1] for line in calls if line.startswith("present "))
                removed = sorted(line.split(" ",1)[1] for line in calls if line.startswith("cleanup "))
                assert created and created == removed

            # Trust the local CA and verify the issued name on every TLS listener.
            ca_context = ssl.create_default_context(cafile=str(source/"test/certs/pebble.minica.pem"))
            # Pin the configured management leaf on OpenSSL builds that support it.
            # Pebble's bundled localhost fixture predates strict AKI requirements.
            if hasattr(ssl, "VERIFY_X509_PARTIAL_CHAIN"):
                ca_context = ssl.create_default_context(cafile=str(source/config["pebble"]["certificate"]))
                ca_context.verify_flags |= ssl.VERIFY_X509_PARTIAL_CHAIN
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}),
                                                 urllib.request.HTTPSHandler(context=ca_context))
            with opener.open(f"https://localhost:{management}/roots/0", timeout=5) as response:
                trust = ssl.create_default_context(cadata=response.read().decode())
            target = json.loads(subprocess.check_output(
                ["cargo","metadata","--format-version","1","--no-deps"],cwd=root))["target_directory"]
            subprocess.run(["cargo","build",*profile,"--locked","-p","mailserver"],cwd=root,check=True)
            binary = Path(target)/("release" if args.release else "debug")/("mailserver.exe" if os.name=="nt" else "mailserver")
            server = launch([str(binary),"run","--data-dir",str(store),"--hostname","mail.rmail.test",
                             "--acme-name","smtp.rmail.test","--acme-name","imap.rmail.test",
                             "--acme-agree-tos","--acme-staging",*validation_args,
                             "--https-listen",addr(0),"--imaps-listen",addr(0),"--submissions-listen",addr(0),
                             "--smtp-listen",addr(0),"--submission-listen",addr(0),"--imap-listen",addr(0)],
                            log,services,env={**os.environ,**hook_env})
            config = store/"runtime-config.json"
            for _ in range(100):
                if server.poll() is not None:
                    raise RuntimeError("Blueberry Mail exited on startup")
                if config.exists():
                    break
                time.sleep(.05)
            runtime = json.loads(subprocess.check_output([str(binary),"config","--data-dir",str(store)]))
            assert runtime["acme"] == {"http_challenge_address":None if args.dns_hook else addr(challenge),"staging":True,"hostnames":["imap.rmail.test","mail.rmail.test","smtp.rmail.test"]}
            endpoints = runtime["listeners"]
            assert {row["protocol"] for row in endpoints} == {"https","imaps","submissions","smtp_starttls","submission_starttls","imap_starttls"}
            peers = []
            for row in endpoints:
                port = int(row["address"].rsplit(":",1)[1])
                protocol = row["protocol"]
                if protocol in {"smtp_starttls", "submission_starttls"}:
                    with smtplib.SMTP("127.0.0.1", port, local_hostname="localhost", timeout=5) as client:
                        client.ehlo()
                        assert client.has_extn("starttls") and not client.has_extn("auth")
                        # Keep TCP on loopback and validate the published name for TLS.
                        client._host = "mail.rmail.test" if protocol == "smtp_starttls" else "smtp.rmail.test"
                        client.starttls(context=trust)
                        peers.append(client.sock.getpeercert(binary_form=True))
                        assert client.ehlo()[0] == 250 and not client.has_extn("starttls")
                        assert client.has_extn("auth") == (protocol == "submission_starttls")
                    continue
                if protocol == "imap_starttls":
                    with imaplib.IMAP4("127.0.0.1", port, timeout=5) as client:
                        assert "STARTTLS" in client.capabilities and "LOGINDISABLED" in client.capabilities
                        client.host = "imap.rmail.test"
                        client.starttls(trust)
                        peers.append(client.sock.getpeercert(binary_form=True))
                        assert "AUTH=PLAIN" in client.capabilities and "STARTTLS" not in client.capabilities
                    continue
                with socket.create_connection(("127.0.0.1",port),timeout=5) as tcp:
                    host = {"https":"mail.rmail.test","imaps":"imap.rmail.test","submissions":"smtp.rmail.test"}[row["protocol"]]
                    with trust.wrap_socket(tcp,server_hostname=host) as tls:
                        peers.append(tls.getpeercert(binary_form=True))
                        if row["protocol"]=="https":
                            tls.sendall(b"GET /api/health HTTP/1.1\r\nHost: mail.rmail.test\r\nConnection: close\r\n\r\n")
                            assert tls.recv(1024).startswith(b"HTTP/1.1 200")
                        else:
                            assert tls.recv(1024).startswith(b"* OK" if row["protocol"]=="imaps" else b"220")
            assert len(set(peers))==1
            admin_port = next(int(row["address"].rsplit(":",1)[1]) for row in endpoints if row["protocol"]=="https")
            def admin_api(method, path, data=None, cookie="", context=trust, host="mail.rmail.test"):
                with closing(http.client.HTTPSConnection(host,admin_port,context=context,timeout=5)) as conn:
                    conn.sock = context.wrap_socket(socket.create_connection(("127.0.0.1",admin_port),timeout=5),server_hostname=host)
                    conn.request(method,"/api/"+path,json.dumps(data) if data else None,headers={
                        "Content-Type":"application/json","X-RMail-Request":"1","Cookie":cookie})
                    response = conn.getresponse()
                    return response.status,response.read(),response.getheader("Set-Cookie")
            credentials = {"login":"operator","password":"pebble test operator password"}
            assert admin_api("POST","setup",credentials)[0]==201
            status,_,cookie = admin_api("POST","session",credentials)
            assert status==204
            status,body,_ = admin_api("GET","statistics/overview",cookie=cookie.split(";")[0])
            assert status==200
            visible = json.loads(body)["acme"]
            renewal = visible.pop("renewal")
            assert visible == runtime["acme"]
            assert renewal["state"]=="scheduled" and renewal["at"]>time.time()

            request = {**runtime["acme"], "http_challenge_address": addr(challenge), "agree_tos": True}
            assert admin_api("PUT","tls/enrollment",request,cookie.split(";")[0])[0] == 409
            if not args.dns_hook:
                # Reuse the CA-issued certificate to check the dashboard path without
                # allowing the real executable to contact a public certificate authority.
                server.terminate()
                server.wait(timeout=10)
                def local_server():
                    config.unlink(missing_ok=True)
                    process = launch([str(binary),"run","--data-dir",str(store),"--local-tls",
                                      "--https-listen",addr(0),"--imaps-listen",addr(0)],
                                     log, services)
                    for _ in range(150):
                        if config.exists() and process.poll() is None:
                            return process, json.loads(config.read_text())["listeners"]
                        time.sleep(.04)
                    raise RuntimeError("Local dashboard did not start")
                def endpoint(rows, protocol):
                    return int(next(row["address"] for row in rows if row["protocol"] == protocol).rsplit(":",1)[1])
                server, endpoints = local_server()
                admin_port = endpoint(endpoints,"https")
                local_path = store/"certificates/dashboard-local.pem"
                # This fixture contains the private key too. Pass only the certificate to the trust store.
                pem = local_path.read_text().split("-----END CERTIFICATE-----")[0]+"-----END CERTIFICATE-----"
                local_context = ssl.create_default_context(cadata=pem)
                def local_api(method,path,data=None,cookie=""):
                    return admin_api(method,path,data,cookie,context=local_context,host="localhost")
                status,_,cookie = local_api("POST","session",credentials)
                assert status == 204
                cookie = cookie.split(";")[0]
                assert local_api("PUT","tls/enrollment", request)[0] == 401
                assert local_api("PUT","tls/enrollment",dict(request,agree_tos=False),cookie)[0] == 400
                assert local_api("PUT","tls/enrollment",dict(request,hostnames=["localhost"]),cookie)[0] == 400
                assert local_api("PUT","tls/enrollment",request,cookie)[0] == 202
                for cycle in range(2):
                    for _ in range(100):
                        try:
                            code,body,_ = admin_api("GET","statistics/overview",cookie=cookie)
                            if code == 200 and json.loads(body)["acme"]["renewal"]["state"] == "scheduled":
                                break
                        except (ssl.SSLError, TypeError):
                            pass
                        time.sleep(.05)
                    else:
                        raise AssertionError("Enrolled certificate did not become active")
                    overview = json.loads(body)
                    assert any(event["action"] == "certificate_enrollment_requested" for event in overview["recent_events"])
                    with socket.create_connection(("127.0.0.1",endpoint(endpoints,"imaps")),timeout=5) as tcp:
                        with trust.wrap_socket(tcp,server_hostname="imap.rmail.test") as tls:
                            assert tls.getpeercert(binary_form=True) == peers[0]
                    assert admin_api("PUT","tls/enrollment",request,cookie)[0] == 202
                    if cycle == 0:
                        server.terminate()
                        server.wait(timeout=10)
                        server,endpoints = local_server()
                        admin_port = endpoint(endpoints,"https")
                # Fail replacement locally before the issuer can contact a public CA.
                (store/"keys/acme-production.json").write_text("invalid fixture")
                replacement = dict(request, staging=False, hostnames=["replacement.rmail.test"])
                assert admin_api("PUT","tls/enrollment",replacement,cookie)[0] == 202
                for cycle in range(2):
                    for _ in range(100):
                        code,body,_ = admin_api("GET","statistics/overview",cookie=cookie)
                        assert code == 200
                        current = json.loads(body)["acme"]
                        if current and current["renewal"]["state"] == "retry":
                            assert current["hostnames"] == replacement["hostnames"]
                            assert current["renewal"]["at"] > time.time()
                            break
                        time.sleep(.05)
                    else:
                        raise AssertionError("Replacement enrollment did not schedule a retry")
                    with socket.create_connection(("127.0.0.1",endpoint(endpoints,"imaps")),timeout=5) as tcp:
                        with trust.wrap_socket(tcp,server_hostname="imap.rmail.test") as tls:
                            assert tls.getpeercert(binary_form=True) == peers[0]
                    if cycle == 0:
                        server.terminate()
                        server.wait(timeout=10)
                        server,endpoints = local_server()
                        admin_port = endpoint(endpoints,"https")
                print("Verified continued HTTPS/IMAPS service and a new retry after a failed replacement and restart.")
                print("Verified dashboard enrollment, consent, live HTTPS/IMAPS activation and restart.")
            print("Verified the renewed certificate and hostnames on HTTPS, implicit TLS and all three SMTP/IMAP STARTTLS listeners.")
        except Exception:
            log.seek(0)
            print(log.read())
            raise
