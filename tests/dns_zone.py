"""Load an exported mail zone into a private Unbound instance and query its wire data."""
from collections import defaultdict
import json
from pathlib import Path
import shlex
import socket
import subprocess
import sys
import tempfile
import time

plan = json.loads(sys.argv[1])
domain = plan["domain"]
zone = sys.stdin.read()
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    # Keep an independent TXT value at the DKIM owner to exercise RRset comparison.
    existing_txt = "existing-verification=retained"
    dkim = next(record for record in plan["records"] if record["value"].startswith("v=DKIM1;"))
    zone += f'{dkim["fqdn"]} IN TXT "{existing_txt}"\n'
    (root / "mail.zone").write_text(
        zone + "@ IN SOA ns hostmaster 1 3600 600 86400 3600\n@ IN NS ns\nns IN A 127.0.0.1\n"
    )
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    config = root / "unbound.conf"
    config.write_text(f'''server:
    interface: 127.0.0.1@{port}
    username: ""
    chroot: ""
    directory: "{root}"
    pidfile: ""
    use-syslog: no
    do-ip6: no
    module-config: "iterator"
    local-zone: "." refuse
    local-zone: "{domain}." transparent
auth-zone:
    name: "{domain}."
    zonefile: "mail.zone"
    for-downstream: yes
''')
    with (root / "unbound.log").open("w+") as log:
        server = subprocess.Popen([sys.argv[2], "-d", "-c", str(config)], stderr=log, stdout=log)
        try:
            def query(name, kind):
                result = subprocess.run(
                    ["dig", "@127.0.0.1", "-p", str(port), "+tcp", "+norecurse", "+noall", "+comments", "+answer",
                     "+timeout=1", "+tries=1", name, kind], capture_output=True, text=True, timeout=3,
                )
                if result.returncode != 0 or "status: NOERROR," not in result.stdout:
                    return None
                return "\n".join(line for line in result.stdout.splitlines()
                                 if line and not line.startswith(";"))

            deadline = time.monotonic() + 5
            while not query(domain + ".", "SOA"):
                if server.poll() is not None or time.monotonic() >= deadline:
                    log.seek(0)
                    raise RuntimeError("Test DNS zone failed to load: " + log.read())
                time.sleep(.05)
            records = list(plan["records"])
            if plan.get("ownership"):
                records.append(plan["ownership"]["record"])
            expected_sets = defaultdict(list)
            expected_sets[(dkim["fqdn"], "TXT")].append(existing_txt)
            for record in records:
                if record["relative_name"] is not None:
                    value = record["value"]
                    if record["kind"] == "MX":
                        value = f'{record["priority"]} {value}'
                    expected_sets[(record["fqdn"], record["kind"])].append(value)
            for fqdn, kind in expected_sets:
                if kind in {"A", "AAAA"}:
                    other = "AAAA" if kind == "A" else "A"
                    if (fqdn, other) not in expected_sets:
                        assert query(fqdn, other) == "", (fqdn, other)
            for (fqdn, kind), expected in expected_sets.items():
                answer = query(fqdn, kind)
                assert answer, (fqdn, kind)
                values = []
                for line in answer.splitlines():
                    owner, ttl, dns_class, observed_kind, value = line.split(None, 4)
                    assert (owner.lower(), int(ttl), dns_class, observed_kind) == (
                        fqdn.lower(), plan["ttl_seconds"], "IN", kind
                    ), line
                    values.append("".join(shlex.split(value)) if kind == "TXT" else value)
                assert sorted(values) == sorted(expected), (fqdn, values, expected)
        finally:
            server.terminate()
            try:
                server.wait(timeout=3)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()
