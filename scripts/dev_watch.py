"""Build changed development sources and run the latest release on the configured dashboard addresses."""
import ipaddress
import os
import shutil
import signal
import subprocess
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FRONT = ROOT / "frontend"
BINARY = ROOT / "target/release/mailserver"
if os.name == "nt":
    BINARY = BINARY.with_suffix(".exe")

running = True
server = None


def stop_watching(*_):
    global running
    running = False


def stamp(path):
    try:
        stat = path.stat()
        return stat.st_ino, stat.st_size, stat.st_mtime_ns
    except FileNotFoundError:
        return None


def snapshot():
    files = [ROOT / "Cargo.toml", ROOT / "Cargo.lock"]
    for directory in ("crates", "migrations"):
        files.extend(p for p in (ROOT / directory).rglob("*")
                     if p.suffix in (".rs", ".toml", ".sql"))
    ui = [FRONT / name for name in ("index.html", "package.json", "package-lock.json",
                                     "tsconfig.json", "vite.config.ts")]
    for directory in ("src", "public"):
        ui.extend(p for p in (FRONT / directory).rglob("*") if p.is_file())
    return {p: stamp(p) for p in files}, {p: stamp(p) for p in ui}


def stop_server():
    global server
    if server and server.poll() is None:
        server.terminate()
        server.wait()
    server = None


def launch():
    global server
    try:
        command = server_command()
        subprocess.run([BINARY, "version"], cwd=ROOT, check=True, timeout=5,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        print(f"New binary could not start: {exc}", flush=True)
        return False
    stop_server()
    if running:
        try:
            server = subprocess.Popen(command, cwd=ROOT)
            return True
        except OSError as exc:
            print(f"Server launch failed: {exc}", flush=True)
    return False


def server_command():
    command = [BINARY, "run", "--data-dir", ROOT / "data"]
    address = os.environ.get("RMAIL_TAILSCALE_IPV4")
    if address:
        ip = ipaddress.IPv4Address(address)
        if ip not in ipaddress.ip_network("100.64.0.0/10"):
            raise ValueError("Expected a Tailscale IPv4 address")
        directory = ROOT / "data/certificates/tailnet"
        inbound_port = os.environ.get("RMAIL_TAILSCALE_SMTP_PORT")
        if inbound_port:
            port = int(inbound_port)
            if not 1 <= port <= 65535:
                raise ValueError("Expected a Tailscale SMTP port between 1 and 65535")
            command.extend(["--smtp-listen", f"{ip}:{port}"])
        return command + ["--remote-dashboard", "--https-listen", f"{ip}:8443",
                          "--imaps-listen", f"{ip}:1993",
                          "--submissions-listen", f"{ip}:1465",
                          "--tls-cert", directory / "dashboard.crt",
                          "--tls-key", directory / "dashboard.key",
                          "--local-dashboard-port", "8443"]
    return command + ["--https-listen", "127.0.0.1:8443"]


def watch():
    previous = installed = deployed = None
    retry_at = 0.0
    build_retry_at = None
    build_delay = 10
    while running:
        current = snapshot()
        changed = current != previous
        if changed:
            build_delay = 10
        if changed or (build_retry_at is not None and time.monotonic() >= build_retry_at):
            previous = current
            try:
                if installed != current[1]:
                    npm = shutil.which("npm")
                    if npm is None:
                        raise FileNotFoundError("npm was not found on PATH")
                    lock = FRONT / "package-lock.json"
                    if (not (FRONT / "node_modules/.bin/vite").exists()
                            or (installed is not None and installed[lock] != current[1][lock])):
                        subprocess.run([npm, "ci"], cwd=FRONT, check=True)
                    subprocess.run([npm, "run", "build"], cwd=FRONT, check=True)
                    installed = current[1]
                subprocess.run(["cargo", "build", "--release", "--locked"], cwd=ROOT, check=True)
            except (OSError, subprocess.CalledProcessError) as exc:
                print(f"Build failed, retrying in {build_delay}s: {exc}", flush=True)
                build_retry_at = time.monotonic() + build_delay
                build_delay = min(build_delay * 2, 300)
            else:
                build_retry_at = None
                deployed = None
                retry_at = 0
        candidate = stamp(BINARY)
        needs_server = server is None or server.poll() is not None
        if candidate and (needs_server or (build_retry_at is None and candidate != deployed)):
            if time.monotonic() >= retry_at:
                if launch():
                    deployed = candidate
                retry_at = time.monotonic() + 10
        time.sleep(2)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, stop_watching)
    signal.signal(signal.SIGINT, stop_watching)
    try:
        watch()
    finally:
        stop_server()
