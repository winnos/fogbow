import os
from pathlib import Path
import subprocess
import sys
import time


def wait_until(ready):
    deadline = time.monotonic() + 10
    while not ready():
        if time.monotonic() >= deadline:
            raise RuntimeError("timed out waiting for zombie fixture")
        time.sleep(0.01)


def is_zombie(pid):
    result = subprocess.run(["/bin/ps", "-o", "state=", "-p", str(pid)],
                            capture_output=True, check=False)
    return result.stdout.strip().startswith(b"Z")


def workload():
    group = os.getpgrp()
    reader, writer = os.pipe()
    if os.fork() == 0:
        os.close(reader)
        with open(os.devnull, "r+b") as null:
            for fd in range(3):
                os.dup2(null.fileno(), fd)
        os.setpgid(0, 0)
        zombie = os.fork()
        if zombie == 0:
            os.setpgid(0, group)
            os._exit(0)
        try:
            wait_until(lambda: is_zombie(zombie))
            os.write(writer, b"1")
            os.close(writer)
            wait_until(Path("reap-zombie").exists)
        finally:
            os.waitpid(zombie, 0)
            Path("zombie-reaped").touch()
            os._exit(0)
    os.close(writer)
    assert os.read(reader, 1) == b"1"
    return 42


def killer(node, source, token):
    zombie = os.fork()
    if zombie == 0:
        os.setsid()
        os._exit(0)
    try:
        wait_until(lambda: is_zombie(zombie))
        try:
            os.killpg(zombie, 0)
        except PermissionError:
            pass
        else:
            raise AssertionError("expected EPERM for a zombie-only process group")
        Path(f"tempest-{token}.pid").write_text(f"G {zombie}")
        return subprocess.run([node, "-e", source, "--", token], timeout=5).returncode
    finally:
        os.waitpid(zombie, 0)


sys.exit(workload() if sys.argv[1] == "workload" else killer(*sys.argv[2:]))
