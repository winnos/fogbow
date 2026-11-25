import json
import os
from pathlib import Path
import shlex
import signal
import subprocess
import sys
import time


ROOT = Path(sys.argv[1]).resolve()
MODE = sys.argv[2]
ARGV = sys.argv[3:]
PROJECT = ROOT / "project"
REMOTE_ROOT = "/tempest-remote-root"
BIN = ROOT / "bin"
TMP = ROOT / "remote-tmp"


def publish(name, value):
    path = ROOT / name
    temporary = ROOT / (name + ".tmp")
    temporary.write_text(value)
    temporary.replace(path)


def record(phase, pid, argv, target, token, cwd="", program="", args=(), env=None):
    call = dict(pid=pid, argv=argv, target=target, token=token, cwd=cwd,
                program=program, args=args, environment=env or {})
    publish(f"{phase}-{pid}.json", json.dumps(call))
    return call


def map_path(word):
    if word == REMOTE_ROOT or word.startswith(REMOTE_ROOT + "/"):
        return str(PROJECT) + word[len(REMOTE_ROOT):]
    return word


def wait_for(path, seconds=5):
    deadline = time.monotonic() + seconds
    while not path.exists():
        if time.monotonic() >= deadline:
            raise RuntimeError(f"timed out waiting for {path.name}")
        time.sleep(0.005)


def group_signal(pid, sig):
    try:
        os.killpg(pid, sig)
    except ProcessLookupError:
        return False
    except PermissionError:
        if sys.platform != "darwin":
            raise
        return False
    return True


def terminate(pid):
    group_signal(pid, signal.SIGTERM)
    deadline = time.monotonic() + 2
    while group_signal(pid, 0):
        if time.monotonic() >= deadline:
            group_signal(pid, signal.SIGKILL)
            break
        time.sleep(0.01)


def cancel_file(token):
    return TMP / f"tempest-{token}.cancel"


def launch(call, source=None):
    token = call["token"]
    # Put the entire emulated launcher, including its startup delay and
    # tombstone check, beyond the reach of a signal to the local client's group.
    publish(f"job-{token}.json", json.dumps(dict(call, source=source)))
    worker = subprocess.Popen(
        [sys.executable, __file__, str(ROOT), "worker", token],
        start_new_session=True,
    )
    done = ROOT / f"done-{token}"
    while not done.exists():
        if worker.poll() is not None and not done.exists():
            return worker.returncode
        time.sleep(0.005)
    worker.wait()
    return int(done.read_text())


def worker(token):
    publish(f"supervisor-{token}.pid", str(os.getpid()))
    info = json.loads((ROOT / f"job-{token}.json").read_text())
    if (ROOT / "slow-start").exists():
        time.sleep(0.2)
        wait_for(ROOT / "release-start")
    real_node = ROOT / "real-node"
    if info["source"] is not None and real_node.exists():
        command = [map_path(info["program"]), *map(map_path, info["args"])]
        env = dict(os.environ, TMPDIR=str(TMP), PATH=f"{BIN}:/usr/bin:/bin")
        env.update({name: map_path(value) for name, value in info["environment"].items()})
        status = subprocess.run(
            [real_node.read_text(), "-e", info["source"], "--", token, *command],
            cwd=map_path(info["cwd"]), env=env,
        ).returncode
    elif cancel_file(token).exists():
        cancel_file(token).unlink(missing_ok=True)
        status = 143
    else:
        program = map_path(info["program"])
        args = list(map(map_path, info["args"]))
        cwd = map_path(info["cwd"])
        env = dict(os.environ, TMPDIR=str(TMP), PATH=f"{BIN}:/usr/bin:/bin")
        env.update({name: map_path(value) for name, value in info["environment"].items()})
        body = (ROOT / "workload").read_text() + f"\n# {ROOT}"
        child = subprocess.Popen(["/bin/sh", "-c", body, program, *args], cwd=cwd,
                                 env=env, start_new_session=True)
        publish(f"remote-{token}.pid", str(child.pid))
        if cancel_file(token).exists():
            group_signal(child.pid, signal.SIGTERM)
            try:
                child.wait(2)
            except subprocess.TimeoutExpired:
                group_signal(child.pid, signal.SIGKILL)
            cancel_file(token).unlink(missing_ok=True)
        status = child.wait()
        group_signal(child.pid, signal.SIGKILL)
    if status < 0:
        status = 128 - status
    publish(f"done-{token}", str(status))
    return status


def kill(token):
    if (ROOT / "ignore-kills").exists():
        return 0
    cancel_file(token).touch()
    pid_file = ROOT / f"remote-{token}.pid"
    if pid_file.exists():
        terminate(int(pid_file.read_text()))
        cancel_file(token).unlink(missing_ok=True)
    return 0


def node(words, argv, target, cwd, forwarded, pid):
    _, option, source, separator, token, *command = words
    assert option == "-e" and separator == "--"
    if source.startswith("// tempest killer"):
        assert not command
        record("kill", pid, argv, target, token)
        real_node = ROOT / "real-node"
        if real_node.exists() and not (ROOT / "ignore-kills").exists():
            return subprocess.run(
                [real_node.read_text(), "-e", source, "--", token],
                env=dict(os.environ, TMPDIR=str(TMP)),
            ).returncode
        return kill(token)
    assert source.startswith("// tempest launcher")
    program, *args = command
    return launch(record("launch", pid, argv, target, token, cwd, program, args,
                         forwarded), source)


def docker(argv):
    flag, endpoint, action, *words = argv
    assert flag == "-H" and endpoint.startswith("unix://")
    if action == "rm":
        flag, name = words
        assert flag == "-f"
        record("kill", os.getpid(), argv, name, name)
        misses = ROOT / "rm-misses"
        if misses.exists() and len(list(ROOT.glob("kill-*.json"))) <= int(misses.read_text()):
            print(f"No such container: {name}", file=sys.stderr)
            return 0
        if (ROOT / "rm-error").exists():
            print(f"Error response from daemon: cannot remove container: {name}", file=sys.stderr)
            return 1
        return kill(name)
    if action == "exec" and words[0] != "-w":
        target, *node_words = words
        return node(node_words, argv, target, "", {}, os.getpid())
    if action == "run":
        rm, init, named, name, mount_flag, _mount, *words = words
        assert (rm, init, named, mount_flag) == ("--rm", "--init", "--name", "--mount")
    else:
        assert action == "exec"
    flag, cwd, *words = words
    assert flag == "-w"
    forwarded = {}
    while words[0] == "-e":
        forwarded[words[1]] = os.environ[words[1]]
        words = words[2:]
    target, *command = words
    if action == "run":
        program, *args = command
        return launch(record("launch", os.getpid(), argv, target, name, cwd, program,
                             args, forwarded))
    return node(command, argv, target, cwd, forwarded, os.getpid())


def ssh(argv):
    assert argv[:3] == ["-T", "-o", "BatchMode=yes"]
    target, line = argv[argv.index("--") + 1:]
    words = shlex.split(line)
    cwd = words[2] if words[0] == "cd" else ""
    names = []
    if cwd:
        for word in words[6:]:
            if "=" not in word:
                break
            names.append(word.split("=", 1)[0])
        line = line.replace("cd -- '" + cwd.replace("'", "'\\''") + "'",
                            "cd -- " + shlex.quote(map_path(cwd)), 1)
    env = dict(os.environ, PATH=f"{BIN}:/usr/bin:/bin", FAKE_SSH_ARGV=json.dumps(argv),
               FAKE_SSH_TARGET=target, FAKE_SSH_CWD=cwd, FAKE_SSH_ENV=json.dumps(names),
               FAKE_SSH_PID=str(os.getpid()))
    os.execve("/bin/sh", ["/bin/sh", "-c", line], env)


if MODE == "worker":
    sys.exit(worker(*ARGV))
if MODE == "docker":
    sys.exit(docker(ARGV))
if MODE == "ssh":
    ssh(ARGV)
if MODE == "node":
    forwarded = {name: os.environ[name] for name in json.loads(os.environ["FAKE_SSH_ENV"])}
    sys.exit(node(["node", *ARGV], json.loads(os.environ["FAKE_SSH_ARGV"]),
                  os.environ["FAKE_SSH_TARGET"], os.environ["FAKE_SSH_CWD"], forwarded,
                  int(os.environ["FAKE_SSH_PID"])))
raise ValueError(MODE)
