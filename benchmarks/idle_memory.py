"""Measure idle server RSS with all listeners on loopback and a disposable empty store."""
import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import ssl
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

from attachment_load import attachment_transfer
from login_load import burst, create_accounts, create_admin_session, mail_ports, session_cookie
from search_load import mailbox_search
from local_setup import first_delivery
from linux_limits import constrained_scope, memory_events


def resident_bytes(pid):
    if os.name == "nt":
        command = ["powershell.exe", "-NoProfile", "-Command", f"(Get-Process -Id {pid}).WorkingSet64"]
        return int(subprocess.check_output(command, timeout=10))
    return 1024 * int(subprocess.check_output(["ps", "-o", "rss=", "-p", str(pid)], timeout=10))


def idle_samples(pid):
    time.sleep(5)
    samples = []
    for i in range(5):
        if i:
            time.sleep(1)
        samples.append(resident_bytes(pid))
    return {"samples_bytes": samples, "median_bytes": statistics.median(samples)}


def compare_authenticated_reading(opener, base, pid):
    cookie = create_admin_session(opener, base)
    req = urllib.request.Request(base + "statistics/overview", headers={"Cookie":cookie})
    with opener.open(req, timeout=5) as response:
        reading = json.load(response)["runtime"]["resident_memory_bytes"]
    return {"overview_bytes": reading, "os_bytes_after_request": resident_bytes(pid)}, cookie


def stop_and_measure_peak(process):
    # wait4 returns this child's lifetime high-water RSS, including short-lived peaks.
    if sys.platform == "darwin" or sys.platform.startswith("linux"):
        process.terminate()
        deadline = time.monotonic() + 10
        while True:
            pid, status, usage = os.wait4(process.pid, os.WNOHANG)
            if pid:
                process.returncode = os.waitstatus_to_exitcode(status)
                if process.returncode != 0:
                    raise RuntimeError(f"Benchmark server exited with status {process.returncode}")
                return usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024)
            if time.monotonic() >= deadline:
                process.kill()
            time.sleep(0.02)
    if os.name == "nt":
        command = ["powershell.exe", "-NoProfile", "-Command",
                   f"(Get-Process -Id {process.pid}).PeakWorkingSet64"]
        return int(subprocess.check_output(command, timeout=10))
    return None


def measure(binary, concurrent_logins=False, attachment_mib=None, search_messages=None, local_setup=False):
    address = "127.0.0.1:0"
    listeners = ["https", "smtp", "submission", "submissions", "imap", "imaps"]
    with tempfile.TemporaryDirectory(prefix="rmail-idle-") as directory:
        root = Path(directory)
        data = root / "data"
        args = [str(binary), "run", "--data-dir", str(data), "--local-tls"]
        for listener in listeners:
            args.extend([f"--{listener}-listen", address])
        log = root / "service.log"
        with log.open("wb") as output:
            started = time.monotonic()
            process = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=output)
        try:
            deadline = time.monotonic() + 30
            while process.poll() is None and time.monotonic() < deadline:
                match = re.search(r"Local HTTPS listener bound[^\n]*127\.0\.0\.1:(\d+)", log.read_text(errors="replace"))
                if match:
                    break
                time.sleep(0.05)
            else:
                raise RuntimeError("Benchmark server failed to start: " + log.read_text(errors="replace"))
            context = ssl.create_default_context(cafile=str(data / "certificates/dashboard-local.pem"))
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), urllib.request.HTTPSHandler(context=context))
            base = f"https://127.0.0.1:{match[1]}/api/"
            with opener.open(base + "health", timeout=5) as health:
                if json.load(health)["status"] != "ready":
                    raise RuntimeError("Benchmark server did not become ready")
            if local_setup:
                ready = time.monotonic()
                first_delivery(opener, base, context)
                delivered = time.monotonic()
                return {"platform": platform.platform(), "machine": platform.machine(),
                        "binary_bytes": binary.stat().st_size, "listeners": listeners,
                        "https_ready_seconds": round(ready - started, 3),
                        "first_verified_delivery_seconds": round(delivered - started, 3)}
            initial = idle_samples(process.pid)
            reading, cookie = compare_authenticated_reading(opener, base, process.pid)
            result = {"platform": platform.platform(), "machine": platform.machine(),
                    "listeners": listeners, "binary_bytes": binary.stat().st_size,
                    "before_setup_idle": initial, "after_login_request": reading,
                    "after_login_idle": idle_samples(process.pid)}
            if concurrent_logins or attachment_mib or search_messages:
                accounts = create_accounts(opener, base, cookie, 8 if concurrent_logins else 1)
                user_cookie = session_cookie(opener, base, accounts[0])
                ports = mail_ports(opener, base, user_cookie)
            if concurrent_logins:
                result["login_bursts"] = [
                    burst(base, context, accounts[:count], lambda: resident_bytes(process.pid))
                    for count in (1, 2, 4, 8)
                ]
                result["mixed_login_burst"] = burst(base, context, accounts[:6],
                                                   lambda: resident_bytes(process.pid), ports)
                result["after_bursts_idle"] = idle_samples(process.pid)
            if attachment_mib:
                match = re.search(r"Mail listener bound[^\n]*127\.0\.0\.1:(\d+)", log.read_text(errors="replace"))
                if not match:
                    raise RuntimeError("Benchmark SMTP listener unavailable")
                result["attachment_transfer"] = attachment_transfer(context, accounts[0], int(match[1]),
                                                                    ports["imap"], attachment_mib, lambda: resident_bytes(process.pid))
                result["after_attachment_idle"] = idle_samples(process.pid)
            if search_messages:
                result["mailbox_search"] = mailbox_search(opener, base, context, accounts[0], user_cookie,
                                                         ports["imap"], search_messages, lambda: resident_bytes(process.pid))
                result["after_search_idle"] = idle_samples(process.pid)
            if concurrent_logins or attachment_mib or search_messages:
                result["lifetime_peak_resident_bytes"] = stop_and_measure_peak(process)
            return result
        finally:
            process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def measure_build(binary, *options):
    with tempfile.TemporaryDirectory(prefix="rmail-build-") as directory:
        snapshot = Path(directory) / binary.name
        shutil.copy2(binary, snapshot)
        digest = hashlib.sha256()
        with snapshot.open("rb") as stream:
            for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(chunk)
        report = measure(snapshot, *options)
        report["binary_sha256"] = digest.hexdigest()
        return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--concurrent-logins", action="store_true",
                        help="measure simultaneous HTTPS and mixed HTTPS, IMAPS and TLS submission logins")
    parser.add_argument("--attachment-mib", type=int, choices=(1, 8, 16),
                        help="receive a MIME attachment of the specified size over SMTP and verify an IMAPS download")
    parser.add_argument("--search-messages", type=int, choices=(128, 1024),
                        help="index a disposable mailbox and verify paginated body searches over HTTPS")
    parser.add_argument("--local-setup", action="store_true",
                        help="time first launch through authenticated local delivery and IMAPS retrieval")
    parser.add_argument("--check-linux-limits", action="store_true",
                        help="require a fresh cgroup scope with one CPU, 512 MiB memory and zero swap")
    args = parser.parse_args()
    if args.local_setup and (args.concurrent_logins or args.attachment_mib or args.search_messages):
        parser.error("--local-setup measures a separate fresh start; run load measurements separately")
    if args.check_linux_limits:
        scope, limits = constrained_scope()
        baseline_events = memory_events(scope)
    report = measure_build(args.binary.resolve(), args.concurrent_logins, args.attachment_mib, args.search_messages, args.local_setup)
    if args.check_linux_limits:
        limits["group_peak_bytes"] = int((scope / "memory.peak").read_text())
        limits["memory_events"] = {key: count - baseline_events[key] for key, count in memory_events(scope).items()}
        report["linux_cgroup"] = limits
    print(json.dumps(report, indent=2))
    if args.check_linux_limits and limits["memory_events"]["oom_kill"]:
        raise SystemExit("A process in the benchmark scope was killed for lack of memory")
