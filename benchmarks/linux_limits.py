"""Collect evidence for the 1 CPU, 512 MiB benchmark from a cgroup v2 scope."""
import os
from pathlib import Path
import sys


def constrained_scope():
    if sys.platform != "linux":
        raise RuntimeError("This benchmark profile requires Linux cgroup v2")
    entry = next((line[3:] for line in Path("/proc/self/cgroup").read_text().splitlines()
                  if line.startswith("0::/")), None)
    if entry is None:
        raise RuntimeError("Could not locate the current cgroup v2 scope")
    scope = Path("/sys/fs/cgroup") / entry.lstrip("/")
    limits = {
        "allowed_cpus": sorted(os.sched_getaffinity(0)),
        "cpu_max": (scope / "cpu.max").read_text().strip(),
        "memory_max_bytes": (scope / "memory.max").read_text().strip(),
        "swap_max_bytes": (scope / "memory.swap.max").read_text().strip(),
    }
    quota, period = limits["cpu_max"].split()
    if (len(limits["allowed_cpus"]) != 1 or quota == "max" or int(quota) != int(period)
            or limits["memory_max_bytes"] != str(512 * 1024 * 1024) or limits["swap_max_bytes"] != "0"):
        raise RuntimeError(f"Expected one CPU, a 512 MiB memory cap and zero swap, got {limits}")
    limits["memory_max_bytes"] = int(limits["memory_max_bytes"])
    limits["swap_max_bytes"] = int(limits["swap_max_bytes"])
    return scope, limits


def memory_events(scope):
    return {key: int(value) for key, value in
            (line.split() for line in (scope / "memory.events").read_text().splitlines())}
