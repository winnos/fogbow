"""Run opt-in app scenarios; compare app-owned readings with approved limits."""
from pathlib import Path
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import threading
import re
import math
import hashlib
import argparse
import fcntl
import select
import signal
import stat
from contextlib import contextmanager
from statistics import median

ROOT = Path(__file__).resolve().parent.parent
PIN = 'c63de15a992d37f0d6cec03ac7631872838602cb'
LARGE = ROOT / 'fixtures/large/TypeScript'
LARGE_UNTRACKED = ROOT / 'fixtures/large-untracked'
LARGE_UNTRACKED_FILE_COUNT = 27_600
LARGE_UNTRACKED_MANIFEST = '.git/tempest-fixture.sha256'
LARGE_LOG = ROOT / 'fixtures/large-log'
LARGE_LOG_PIN = '7fa20df5d4cf0c127525d3d75a09d072587cf60b'
LARGE_LOG_ROWS = 100_000
LARGE_LOG_PAGES = 50
MONITOR_INTERVAL_MS = 200


def binary_digest(path):
    digest = hashlib.sha256()
    with path.open('rb') as executable:
        for chunk in iter(lambda: executable.read(1024 * 1024), b''):
            digest.update(chunk)
    return digest.hexdigest()


@contextmanager
def frozen_binary(variable):
    release = ROOT / 'target/release'
    default = release / 'tempest'
    selected = Path(os.environ.get(variable, str(default))).expanduser()
    binary = selected.resolve()
    if ((Path(os.path.abspath(selected)).is_relative_to(release)
         and Path(os.path.abspath(selected)) != default)
            or (binary.is_relative_to(release.resolve()) and binary != release.resolve() / 'tempest')):
        raise RuntimeError(f'only tempest may be selected inside {release}')
    if not binary.is_file() or not os.access(binary, os.X_OK):
        raise RuntimeError(f'{variable}: executable is unavailable: {binary}')
    identity = {'binary': str(binary), 'sha256': binary_digest(binary)}
    try:
        yield identity
    finally:
        if not binary.is_file() or binary_digest(binary) != identity['sha256']:
            raise RuntimeError(f'binary changed during the set: {binary}')


def inherited_names():
    selectors = {'TEMPEST_PERF_BINARY', 'TEMPEST_SHOTS_BINARY'}
    prefixes = ('TEMPEST_PERF_', 'Malloc', 'DYLD_', 'MIMALLOC_', '_RJEM_')
    names = sorted(os.environ)
    forbidden = [name for name in names if name not in selectors
                 and (name in {'TEMPEST_PROFILE', 'MALLOC_CONF'} or name.startswith(prefixes))]
    if forbidden:
        raise RuntimeError('perturbing environment: ' + ', '.join(forbidden))
    return names


def command(*args):
    return subprocess.check_output(args, text=True).strip()


def main_display(snapshot):
    for adapter in json.loads(snapshot)['SPDisplaysDataType']:
        for display in adapter.get('spdisplays_ndrvs', []):
            if display.get('spdisplays_main') == 'spdisplays_yes':
                # Use the current mode, since the nominal mode can advertise an
                # upper refresh rate even when the current cadence is unknown.
                rate = re.search(r'@\s*([0-9.]+)Hz', display.get('spdisplays_resolution', ''))
                hz = float(rate[1]) if rate else None
                return {'name': display['_name'], 'id': int(display['_spdisplays_displayID'], 16),
                        'hz': hz if hz and hz > 0 else None}
    raise RuntimeError('main display is unavailable')


def check_display(expected, observed):
    if (observed['name'] != expected['name'] or observed['id'] != expected['id']
            or observed['hz'] is None or abs(1000 / observed['hz'] - 1000 / expected['hz']) > 0.1):
        raise Interrupted('display')


def require_fold_display(display):
    if display['name'] != 'DELL P2425H' or display['hz'] != 100:
        raise NotRun('display', 'perf-fold requires DELL P2425H main at 100 Hz. '
                     f"Observed {display['name']} at {display['hz']} Hz")


class NotRun(RuntimeError):
    def __init__(self, reason, detail):
        self.reason = reason
        super().__init__(f'NOT RUN ({reason}): {detail}')


class Interrupted(RuntimeError):
    def __init__(self, reason):
        super().__init__(f'INVALID ({reason})')


class Window:
    def __init__(self, name, minutes):
        self.path = ROOT / 'target/perf/windows' / f'{name}.jsonl'
        self.seconds = minutes * 60
        self.start = None

    def __enter__(self):
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self.ledger = self.path.open('a+')
        try:
            fcntl.flock(self.ledger, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.ledger.seek(0)
            self.events = [json.loads(line) for line in self.ledger]
            if self.events:
                opening = next((row for row in self.events if row["event"] == "open"), None)
                if opening is None:
                    return self
                if opening['seconds'] != self.seconds:
                    raise RuntimeError('measurement window budget differs from its ledger')
                self.start = opening['monotonic']
        except BaseException:
            self.ledger.close()
            raise
        return self

    def __exit__(self, *_):
        self.ledger.close()

    def record(self, event, **data):
        row = {'event': event, 'at_ns': time.time_ns(), 'monotonic': time.monotonic(), **data}
        self.events.append(row)
        self.ledger.write(json.dumps(row) + '\n')
        self.ledger.flush()
        return row

    def open(self):
        if self.start is None:
            self.start = self.record('open', seconds=self.seconds)['monotonic']

    def remaining(self):
        if self.start is None:
            return self.seconds
        elapsed = time.monotonic() - self.start
        return max(0, self.seconds - elapsed) if elapsed >= 0 else 0

    def require(self, seconds, unit):
        if self.remaining() < seconds:
            self.record('not-run', unit=unit, reason='budget', expected_seconds=seconds)
            raise NotRun('budget', f'{unit} requires {seconds:g} s')

    def check_unit(self, kind):
        durations = [row['seconds'] for row in self.events
                     if row['event'] == 'complete' and row['kind'] == kind]
        self.require(1.5 * max(durations) if durations else 300, kind)

    @contextmanager
    def unit(self, kind, label):
        self.check_unit(kind)
        started = time.monotonic()
        try:
            yield
        except (RuntimeError, subprocess.SubprocessError, OSError, KeyError, ValueError) as error:
            self.record('incomplete', kind=kind, label=label, status=str(error))
            raise
        else:
            self.record('complete', kind=kind, label=label, seconds=time.monotonic() - started)

    def wait(self, seconds, reason):
        if self.remaining() < seconds:
            self.record('not-run', reason=reason)
            raise NotRun(reason, 'no time to complete preflight before window expires')
        threading.Event().wait(seconds)


def window_state(*args):
    return json.loads(command(str(ROOT / 'target/perf-window-state'), *map(str, args)))


def load_average():
    raw = command('/usr/sbin/sysctl', '-n', 'vm.loadavg')
    return float(raw.strip('{} ').split()[0]), raw


def hid_idle_ns():
    raw = command('/usr/sbin/ioreg', '-c', 'IOHIDSystem')
    match = re.search(r'"HIDIdleTime"\s*=\s*(\d+)', raw)
    if not match:
        raise RuntimeError('IOHIDSystem has no HIDIdleTime')
    return int(match[1])


def launch_snapshot():
    displays = command('/usr/sbin/system_profiler', 'SPDisplaysDataType', '-json')
    thermal = command('/usr/bin/pmset', '-g', 'therm')
    disk = command('/bin/df', '-h', '/')
    idle = hid_idle_ns()
    hid_at_ns = time.time_ns()
    monitor = window_state('--preflight')
    load1, load = load_average()
    return {'at_ns': time.time_ns(), 'load1': load1, 'load': load,
            'hid_idle_ns': idle, 'hid_at_ns': hid_at_ns, 'monitor': monitor, 'display': main_display(displays),
            'displays': displays, 'thermal': thermal, 'disk': disk}


def preflight(window, context, fresh_since=None):
    window.open()
    while True:
        window.require(0.001, context['attempt'])
        try:
            state = launch_snapshot()
            context.setdefault('preflight', []).append(state)
            if abs(state['hid_idle_ns'] - state['monitor']['hid_idle_ns']) > 2_000_000_000:
                raise RuntimeError('HID idle sources differ by more than 2 s')
        except (OSError, subprocess.SubprocessError, RuntimeError, ValueError, KeyError) as error:
            raise NotRun('monitor', str(error)) from error
        if state['load1'] >= 30:
            window.wait(120, 'load')
            continue
        fresh = 45 - (time.monotonic() - fresh_since) if fresh_since is not None else 0
        idle_remaining = 45 - min(state['hid_idle_ns'], state['monitor']['hid_idle_ns']) / 1e9
        wait = max(fresh, idle_remaining)
        if wait > 0:
            window.wait(wait, 'idle')
            continue
        window.require(0.001, context['attempt'])
        return state


def trip(previous, current, pid, active):
    if current is None:
        return 'monitor'
    if current['hid_idle_ns'] < previous['hid_idle_ns']:
        return 'hid'
    if active or current['frontmost_pid'] == pid:
        if current['frontmost_pid'] != pid:
            return 'focus'
        if not current['onscreen'] or current['higher_window_bounds_overlap_percent'] > 0:
            return 'occlusion'
    return None


def terminate_group(process):
    stop = time.monotonic() + 5

    def signal_group(sig):
        try:
            os.killpg(process.pid, sig)
            return True
        except ProcessLookupError:
            process.poll()
        except PermissionError:
            if sys.platform != 'darwin':
                raise
            # Darwin can report EPERM before the exiting leader is reapable.
            if process.poll() is not None:
                return False
            if time.monotonic() >= stop:
                raise
            return True
        return False

    if not signal_group(signal.SIGTERM):
        return
    while time.monotonic() < stop:
        process.poll()
        if not signal_group(0):
            return
        threading.Event().wait(0.05)
    signal_group(signal.SIGKILL)
    process.wait()


def guarded_wait(process, log, before, window, timeout, pauses=None):
    with log.with_suffix('.monitor.stderr').open('xb') as errors, \
            log.with_suffix('.monitor.jsonl').open('x') as trace:
        try:
            probe = subprocess.Popen([str(ROOT / 'target/perf-window-state'), '--watch',
                                      str(process.pid), str(MONITOR_INTERVAL_MS)], stdout=subprocess.PIPE,
                                     stderr=errors, start_new_session=True)
        except OSError as error:
            raise Interrupted('monitor') from error
        fd = probe.stdout.fileno()
        buffered = b''
        previous = before['monitor']
        active = False
        exited = False
        teardown = None
        last = time.monotonic()
        deadline = last + timeout
        try:
            poller = select.poll()
            poller.register(fd, select.POLLIN)
            while True:
                line, newline, rest = buffered.partition(b'\n')
                while not newline:
                    if exited and not active:
                        wait_ms = math.ceil((deadline - time.monotonic()) * 1000)
                        if wait_ms <= 0:
                            raise Interrupted('monitor')
                    else:
                        wait_ms = 0 if exited else 50
                    if not poller.poll(wait_ms):
                        break
                    chunk = os.read(fd, 65536)
                    if not chunk:
                        raise Interrupted('monitor')
                    buffered += chunk
                    line, newline, rest = buffered.partition(b'\n')
                    if not exited:
                        break
                if newline:
                    buffered = rest
                    try:
                        decoded = (line + newline).decode()
                        trace.write(decoded)
                        trace.flush()
                        if teardown:
                            raise Interrupted(teardown)
                        current = json.loads(decoded)
                        reason = trip(previous, current, process.pid, active)
                        if exited and reason in {'focus', 'occlusion'}:
                            # Teardown is allowed only if this is the final tick.
                            teardown = reason
                        elif reason:
                            # An ordinary process exit can remove its window between ticks.
                            if (reason in {'focus', 'occlusion'}
                                    and process.poll() is not None):
                                return
                            raise Interrupted(reason)
                        active |= current['frontmost_pid'] == process.pid
                        previous = current
                        last = time.monotonic()
                    except (ValueError, KeyError, TypeError) as error:
                        raise Interrupted('monitor') from error
                elif exited:
                    if active:
                        return
                    raise Interrupted('monitor')
                elif time.monotonic() - last > 1:
                    raise Interrupted('monitor')
                if exited:
                    continue
                if process.poll() is not None:
                    if active:
                        return
                    # Allow a 200 ms cadence plus computation for an in-flight tick.
                    exited = True
                    deadline = time.monotonic() + 0.4
                    continue
                window.require(0.001, log.stem)
                if pauses:
                    pauses.poll(process.pid)
                if time.monotonic() >= deadline:
                    raise RuntimeError(f'{log.stem}: process exceeded {timeout:g} s')
        finally:
            terminate_group(probe)
            probe.stdout.close()


def run_pair(run_attempt, destination, stem, window, retry_allowed=True):
    original = destination.name
    retry = 0
    fresh_since = None
    while True:
        try:
            for attempt in [1, 2]:
                record = run_attempt(destination / f'{stem}-{attempt}.log', fresh_since)
                fresh_since = None
            return record
        except Interrupted as error:
            window.record('invalid', label=destination.name, set_label=original,
                          scenario=stem, status=str(error))
            fresh_since = time.monotonic()
            if not retry_allowed:
                raise
            window.check_unit('warm/read retry')
            retry += 1
            destination = destination.parent / f'{original}-i{retry}'
            while destination.exists():
                retry += 1
                destination = destination.parent / f'{original}-i{retry}'
            destination.mkdir()


PAUSE_LINE = re.compile(r'tempest-perf-pause(-sample)? point=([a-z-]+) pid=(\d+) '
                        r'rss_mb=([0-9.]+) at_ns=(\d+)')
TOOL_OUTPUT_LIMIT = 5_000_000


def pair_pause_samples(pauses, record, pid):
    for pause in pauses:
        point = pause['point']
        marks = [mark['resident_mb'] for mark in record['memory'] if mark['name'] == point]
        if (pause['pid'] != pid or len(marks) != 1
                or abs(pause['rss_mb'] - marks[0]) > 0.000001):
            raise RuntimeError(f'{point}: pause lacks its same-process Mach RSS mark')
        readings = [(pause['at_ns'], pause['rss_mb']), *pause['rss_samples']]
        for tool in pause['tools']:
            for event in ['start', 'end']:
                at = tool[f'{event}_ns']
                if at is not None:
                    closest = min(readings, key=lambda sample: abs(sample[0] - at))
                    tool[f'{event}_rss_mb'] = closest[1]
                    tool[f'{event}_rss_at_ns'] = closest[0]
                    tool[f'{event}_rss_drift_mb'] = closest[1] - pause['rss_mb']
    return pauses


class DiagnosticTool:
    def __init__(self, name, args, destination, runtime, data=None):
        self.name = name
        self.destination = destination
        self.raw = runtime / f'{name}.stdout'
        self.data = data
        self.start_ns = time.time_ns()
        self.process = None
        self.error = None
        try:
            with self.raw.open('wb') as output:
                self.process = subprocess.Popen(args, stdout=output, stderr=subprocess.STDOUT,
                                                start_new_session=True)
        except OSError as error:
            self.error = str(error)

    def output_size(self, path):
        return path.stat().st_size if path and path.is_file() else 0

    def bounded_output(self, source, destination):
        if source and source.is_file():
            with source.open('rb') as raw:
                destination.write_bytes(raw.read(TOOL_OUTPUT_LIMIT))

    def started_trace(self):
        if not self.process or self.process.poll() is not None:
            return False
        with self.raw.open('rb') as output:
            return b'Starting recording' in output.read(4096)

    def result(self, cutoff=False):
        code = self.process.poll() if self.process else None
        oversized = max(self.output_size(self.raw), self.output_size(self.data)) > TOOL_OUTPUT_LIMIT
        if self.process and code is None:
            if not cutoff and not oversized:
                return None
            try:
                os.killpg(self.process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            self.process.wait()
        self.bounded_output(self.raw, self.destination)
        if self.data:
            self.bounded_output(self.data, self.destination.with_suffix('.json'))
        error = self.error
        if oversized:
            error = 'tool output exceeded 5 MB'
        elif cutoff and code is None:
            error = 'tool exceeded its time budget'
        elif code not in (None, 0):
            error = f'exit={code}'
        elif self.data and not self.output_size(self.data):
            error = 'no JSON output'
        return {'name': self.name, 'start_ns': self.start_ns, 'end_ns': time.time_ns(),
                'output': str(self.destination), 'error': error}


class DiagnosticPauses:
    def __init__(self, options, runtime, log):
        self.options = options
        self.runtime = Path(runtime)
        self.gate = self.runtime / 'gate'
        self.log = log
        self.pauses = []
        self.tool = None
        self.trace = None
        self.waiting = None
        self.offset = 0
        self.pending_lines = b''

    def settings(self):
        return {'TEMPEST_PERF_GATE': str(self.gate),
                'TEMPEST_PERF_PAUSE': ','.join(self.options.pause)}

    def release(self):
        self.waiting['released_ns'] = time.time_ns()
        temporary = self.gate.with_suffix('.tmp')
        temporary.write_text(self.waiting['point'] + '\n')
        temporary.replace(self.gate)
        self.waiting = None

    def read_messages(self, pid):
        with self.log.with_suffix('.stderr').open('rb') as stderr:
            stderr.seek(self.offset)
            data = self.pending_lines + stderr.read()
            self.offset = stderr.tell()
        *lines, self.pending_lines = data.split(b'\n')
        for line in lines:
            entry = PAUSE_LINE.fullmatch(line.decode(errors='replace'))
            if not entry:
                continue
            sample, point, owner, rss, at = entry.groups()
            if point not in self.options.pause or int(owner) != pid:
                raise RuntimeError(f'{point}: mismatched diagnostic point or process')
            rss, at = float(rss), int(at)
            if sample:
                pause = next((pause for pause in reversed(self.pauses) if pause['point'] == point), None)
                if not pause:
                    raise RuntimeError(f'{point}: diagnostic RSS sample preceded its pause')
                pause['rss_samples'].append((at, rss))
                continue
            if self.waiting is not None or any(pause['point'] == point for pause in self.pauses):
                raise RuntimeError(f'{point}: overlapping or repeated diagnostic pause')
            self.waiting = {'point': point, 'pid': pid, 'rss_mb': rss, 'at_ns': at,
                            'rss_samples': [], 'tools': []}
            self.pauses.append(self.waiting)
            self.wait_started = time.monotonic()

    def start_tool(self, pid):
        point = self.waiting['point']
        base = self.log.with_suffix(f'.{point}')
        if self.options.trace_seconds and point == 'before-scroll':
            if shutil.disk_usage('/').free < 20 * 1024 ** 3:
                raise NotRun('tool', 'less than 20 GiB free before trace')
            bundle = base.with_suffix(f'.{point}.trace')
            self.trace = DiagnosticTool(
                'xctrace', ['/usr/bin/xctrace', 'record', '--template', 'System Trace',
                           '--attach', str(pid), '--time-limit', f'{self.options.trace_seconds}s',
                           '--output', str(bundle)], base.with_suffix(f'.{point}.xctrace.log'),
                self.runtime)
            self.trace.bundle = bundle
            self.tool = self.trace
        elif self.options.inspect:
            commands = [('vmmap', ['/usr/bin/vmmap', '-summary', str(pid)], None),
                        ('heap', ['/usr/bin/heap', '-z', str(pid)], None),
                        ('footprint', ['/usr/bin/footprint', '-j',
                                       str(self.runtime / 'footprint.json'), str(pid)],
                         self.runtime / 'footprint.json')]
            name, args, json_file = commands[len(self.waiting['tools'])]
            if json_file:
                json_file.unlink(missing_ok=True)
            self.tool = DiagnosticTool(name, args, base.with_suffix(f'.{point}.{name}.log'),
                                       self.runtime, json_file)

    def poll(self, pid):
        self.read_messages(pid)
        if self.waiting is None:
            return
        if self.tool is None:
            self.start_tool(pid)
        if self.tool is None:
            self.release()
            return
        if self.tool is self.trace and self.tool.started_trace():
            self.trace.attached_ns = time.time_ns()
            self.trace.pause = self.waiting
            self.tool = None
            self.release()
            return
        result = self.tool.result(cutoff=time.monotonic() - self.wait_started >= 58)
        if result is None:
            return
        if self.tool is self.trace and result['error'] is None:
            result['error'] = 'trace ended before attachment was observed'
        self.waiting['tools'].append(result)
        self.tool = None
        if result['error'] or len(self.waiting['tools']) == 3:
            self.release()

    def finish(self, pid, window):
        self.read_messages(pid)
        if self.trace is None or not hasattr(self.trace, 'pause'):
            return
        trace = self.trace
        wait = min(window.remaining(), self.options.trace_seconds + 5)
        if trace.process and trace.process.poll() is None:
            try:
                trace.process.wait(timeout=wait)
            except subprocess.TimeoutExpired:
                pass
        result = trace.result(cutoff=True)
        result['attached_ns'] = trace.attached_ns
        result['bundle'] = str(trace.bundle)
        trace.pause['tools'].append(result)
        if result['error'] is None:
            summary = trace.destination.with_suffix('.summary.xml')
            export = DiagnosticTool('xctrace-export', ['/usr/bin/xctrace', 'export', '--input',
                                    str(trace.bundle), '--toc'], summary, self.runtime)
            if export.process:
                try:
                    export.process.wait(timeout=min(window.remaining(), 10))
                except subprocess.TimeoutExpired:
                    pass
            trace.pause['tools'].append(export.result(cutoff=True))

    def close(self):
        for tool in (self.tool, self.trace if self.trace is not self.tool else None):
            if tool and tool.process and tool.process.poll() is None:
                terminate_group(tool.process)
                result = tool.result()
                pause = self.waiting or getattr(tool, 'pause', None)
                if pause:
                    pause['tools'].append(result)


LANGUAGE_PHASE_BUDGETS = {
    'readiness/adoption': 60, 'signature': 30, 'usage': 90, 'kept-usage': 15,
    'structure': 30, 'workspace-symbol': 30, 'hover': 30,
}
LANGUAGE_PROCESS_OVERHEAD = 15


def process_limit(scenario, snippet=False):
    if snippet:
        return 120
    if scenario == 'perf-lsp':
        return sum(LANGUAGE_PHASE_BUDGETS.values()) + LANGUAGE_PROCESS_OVERHEAD
    if scenario == 'perf-usages':
        return 125
    if scenario == 'perf-git-log':
        return 120
    if scenario == 'perf-web':
        # Allow the full serial web workload on debug builds. The driver
        # still enforces each phase's submission deadline.
        return 180
    if scenario == 'perf-frameworks':
        return 180
    if scenario == 'perf-python-typing':
        return 180
    if scenario == 'perf-rust':
        return 180
    if scenario == 'perf-agent-chat':
        return 240
    return 180 if scenario in {'perf-completion', 'perf-postfix'} else 45


def language_readiness_delayed(stderr, trace):
    state = re.search(r'^tempest-perf-language-readiness settled=(true|false) '
                      r'progress_seen=(true|false) progress_end=(true|false)$', stderr, re.M)
    if (state is None or state[3] != 'false'
            or 'panicked at' in stderr or 'tempest-lsp-failed:' in stderr
            or not trace.is_file()):
        return False
    pending_initialize = set()
    active_progress = set()
    try:
        with trace.open() as wire:
            for line in wire:
                entry = json.loads(line)
                message = entry.get('message', {})
                method = message.get('method')
                if entry.get('direction') == 'Sent' and method == 'initialize':
                    pending_initialize.add(message['id'])
                if entry.get('direction') != 'Received':
                    continue
                if method is None and 'id' in message:
                    pending_initialize.discard(message['id'])
                if method == '$/progress':
                    params = message['params']
                    token = params['token']
                    kind = params['value']['kind']
                    if kind == 'begin':
                        active_progress.add(token)
                    elif kind == 'end':
                        active_progress.discard(token)
    except (OSError, KeyError, TypeError, ValueError):
        return False
    return bool(active_progress or (state[1] == 'false' and pending_initialize))


def language_process_overhead(stderr, process_ms):
    start = re.search(r'^tempest-perf-language-phase readiness/adoption begin at_ms=([0-9.]+)$',
                      stderr, re.M)
    end = re.search(r'^tempest-perf-language-phase hover end at_ms=([0-9.]+)$', stderr, re.M)
    if start and end:
        return float(start[1]) + max(0, process_ms - float(end[1]))
    return None


def run(scenario, fixture, log, identity, file=None, memory=None,
        *, display=None, window=None, fresh_since=None, diagnostic=None, snippet=False):
    with tempfile.TemporaryDirectory(prefix='tempest-perf-runtime-') as runtime:
        if scenario in {'perf-todo-tree', 'perf-code-vision', 'perf-navigation-dropdown'}:
            # Each workload writes its own fixture into a fresh project.
            folder = {'perf-todo-tree': 'todo-project', 'perf-code-vision': 'vision-project',
                      'perf-navigation-dropdown': 'navigation-project'}[scenario]
            fixture = Path(runtime, folder)
            fixture.mkdir()
        if scenario == 'perf-frameworks':
            fixture = Path(runtime, 'frameworks-project')
            fixture.mkdir()
            prepare_npm_perf_fixture(fixture)
        if scenario == 'perf-python-typing':
            fixture = Path(runtime, 'python-typing-project')
            fixture.mkdir()
        if scenario == 'perf-rust':
            fixture = shutil.copytree(fixture, Path(runtime, 'rust-sample'),
                                      symlinks=True, ignore=shutil.ignore_patterns('target'))
        if scenario == 'perf-agent-chat':
            fixture = Path(runtime, 'agent-chat-project')
            fixture.mkdir()
            (fixture / 'notes.txt').write_text('Agent Chat workload\n')
        Path(runtime, 'trust.json').write_text('[]\n')
        settings = {'TEMPEST_SCENE': scenario, 'TEMPEST_MEASURE': '1',
                    'TEMPEST_APPEARANCE': 'dark', 'TMPDIR': runtime,
                    'PATH': str(ROOT/'fixtures/ts-sample/node_modules/.bin') + os.pathsep + os.environ.get('PATH',''),
                    'TEMPEST_LSP_LOG': str(log.with_suffix('.lsp.jsonl'))}
        if file:
            settings['TEMPEST_PERF_FILE'] = file
        if memory:
            settings['TEMPEST_PERF_MEMORY_KIND'] = memory
        if snippet:
            settings['TEMPEST_PERF_COMPLETION_PHASE'] = 'snippet'
        pauses = None
        if diagnostic:
            settings['TEMPEST_PERF_DIAGNOSTIC'] = '1'
            if diagnostic.pause:
                pauses = DiagnosticPauses(diagnostic, runtime, log)
                settings.update(pauses.settings())
            if diagnostic.profile:
                settings['TEMPEST_PROFILE'] = '1'
        context = {**identity, 'label': log.parent.name, 'attempt': log.stem, 'expected_display': display,
                   'inherited_names': inherited_names(), 'settings': settings}
        machine_path = log.with_suffix('.machine.json')
        out_path, err_path = log.with_suffix('.stdout'), log.with_suffix('.stderr')
        try:
            before = preflight(window, context, fresh_since)
            if display is not None:
                check_display(display, before['display'])
            settings['TEMPEST_PROCESS_START_NS'] = str(time.time_ns())
            context['process_start_ns'] = int(settings['TEMPEST_PROCESS_START_NS'])
            interruption = None
            with out_path.open('xb') as out, err_path.open('xb') as err:
                process = subprocess.Popen([identity['binary'], str(fixture)],
                                           env={**os.environ, **settings}, stdout=out, stderr=err,
                                           start_new_session=True)
                context['pid'] = process.pid
                try:
                    timeout = process_limit(scenario, snippet) + (60 * len(diagnostic.pause) if pauses else 0)
                    try:
                        guarded_wait(process, log, before, window, timeout, pauses)
                    except Interrupted as error:
                        if process.poll() is None:
                            raise
                        # Classify the natural exit before a guard trip can mask a crash.
                        interruption = error
                    context['process_end_ns'] = time.time_ns()
                    if pauses and not process.returncode and interruption is None:
                        pauses.finish(process.pid, window)
                finally:
                    terminate_group(process)
                    if pauses:
                        pauses.close()
                        log.with_suffix('.pauses.json').write_text(json.dumps(pauses.pauses, indent=2) + '\n')
                    context.setdefault('process_end_ns', time.time_ns())
                    try:
                        context['postflight'] = launch_snapshot()
                    except (OSError, subprocess.SubprocessError, RuntimeError, ValueError) as error:
                        context['postflight_error'] = str(error)
                    stderr = err_path.read_text(errors='replace')
                    log.write_text(out_path.read_text(errors='replace') + stderr)
            if (process.returncode == 1 and 'panicked at' not in stderr
                    and 'tempest-perf-failed: foreground lost before scripted input' in stderr.splitlines()):
                raise Interrupted('focus')
            if scenario == 'perf-lsp':
                context['language_process_overhead_ms'] = language_process_overhead(
                    stderr, (context['process_end_ns'] - context['process_start_ns']) / 1e6)
                if process.returncode == 1 and language_readiness_delayed(
                        stderr, log.with_suffix('.lsp.jsonl')):
                    raise NotRun('server readiness', f'phase readiness/adoption: see {log}')
            if process.returncode or 'panicked at' in stderr or 'tempest-perf-failed' in stderr:
                raise RuntimeError(f'{scenario}: exit={process.returncode}\n{stderr}')
            if interruption is not None:
                raise interruption
            if 'postflight_error' in context:
                raise Interrupted('monitor')
            postflight = context['postflight']
            if postflight['hid_at_ns'] - postflight['hid_idle_ns'] >= context['process_start_ns']:
                raise Interrupted('hid')
            lines = [line.removeprefix('tempest-measure-json ') for line in stderr.splitlines()
                     if line.startswith('tempest-measure-json ')]
            if len(lines) != 1:
                raise RuntimeError(f'{scenario}: expected exactly one measurement record; see {log}')
            value = json.loads(lines[0])
            if value['submission_errors']:
                raise RuntimeError(f'submission failed: {value["submission_errors"]}')
            if scenario == 'perf-agent-chat':
                agent_chat_readings(value)
            if scenario == 'perf-large-untracked':
                large_untracked_readings(value)
            if scenario == 'perf-git-log':
                git_log_readings(value)
            if scenario == 'perf-todo-tree':
                todo_tree_readings(value)
            if scenario == 'perf-code-vision':
                code_vision_readings(value)
            if scenario == 'perf-navigation-dropdown':
                navigation_dropdown_readings(value)
            if scenario == 'perf-frameworks':
                prefix = 'tempest-perf-frameworks-json '
                workload = [line.removeprefix(prefix) for line in stderr.splitlines()
                            if line.startswith(prefix)]
                if len(workload) != 1:
                    raise RuntimeError('perf-frameworks requires exactly one workload record')
                value['frameworks'] = json.loads(workload[0])
                frameworks_readings(value)
            if scenario == 'perf-python-typing':
                prefix = 'tempest-perf-python-typing-json '
                workload = [line.removeprefix(prefix) for line in stderr.splitlines()
                            if line.startswith(prefix)]
                if len(workload) != 1:
                    raise RuntimeError('perf-python-typing requires exactly one workload record')
                value['python_typing'] = json.loads(workload[0])
                python_typing_readings(value)
            if scenario == 'perf-rust':
                prefix = 'tempest-perf-rust-json '
                workload = [line.removeprefix(prefix) for line in stderr.splitlines()
                            if line.startswith(prefix)]
                if len(workload) != 1:
                    raise RuntimeError('perf-rust requires exactly one workload record')
                value['rust'] = json.loads(workload[0])
                rust_readings(value)
            if pauses:
                measured = pair_pause_samples(pauses.pauses, value, process.pid)
                if {pause['point'] for pause in measured} != set(diagnostic.pause):
                    raise RuntimeError(f'{scenario}: requested pause point was not reached')
                log.with_suffix('.pauses.json').write_text(json.dumps(measured, indent=2) + '\n')
                value['diagnostic_pauses'] = measured
                errors = [tool for pause in measured for tool in pause['tools'] if tool['error']]
                if errors:
                    error = errors[0]
                    raise NotRun('tool', f'{error["name"]}: {error["error"]}; see {error["output"]}')
            if display is not None:
                ids = value.get('window_display_ids')
                refresh = value['refresh_ms']
                context['window_display'] = {'ids': ids, 'refresh_ms': refresh}
                check_display(display, postflight['display'])
                if ids != [display['id']] or refresh is None or abs(refresh - 1000 / display['hz']) > 0.1:
                    raise Interrupted('display')
                value['window_display'] = {'id': ids[0], 'name': before['display']['name'], 'refresh_ms': refresh}
                context['window_display'] = value['window_display']
        except (RuntimeError, subprocess.SubprocessError, OSError, KeyError, ValueError) as error:
            context['status'] = str(error)
            raise
        else:
            context['status'] = 'complete'
            log.with_suffix('.record.json').write_text(json.dumps(value, indent=2) + '\n')
            return value
        finally:
            machine_path.write_text(json.dumps(context, indent=2) + '\n')


COMPLETION_INFORMATIONAL_ROWS = {
    'completion_response_ms': 500, 'completion_show_ms': 16, 'completion_accept_ms': 16,
    'completion_resolve_ms': 500, 'completion_doc_show_ms': 16,
}
FOLD_INFORMATIONAL_ROWS = {'fold_scroll_frame_p95': 10, 'fold_keystroke_p95': 10}
GIT_INFORMATIONAL_ROWS = {
    'marker_keystroke_p95': 10, 'marker_recompute_ms': None, 'diff_open_ms': 500,
    'diff_scroll_frame_p95': 10, 'diff_unified_scroll_frame_p95': 10,
    'merge_scroll_frame_p95': 10,
}
GIT_LOG_INFORMATIONAL_ROWS = {
    'log_first_page_ms': 1000,
    'log_scroll_frame_p95': 10,
    'log_page_adopt_frame_p95': 16,
    'log_all_pages_ms': None,
    'log_rss_delta_mb': 200,
}

SEARCH_INFORMATIONAL_ROWS = {
    'find_tree_first_result_ms': 500,
    'find_tree_search_ms': None,
    'find_tree_scroll_frame_p95': 10,
    'find_tree_expand_all_ms': 16,
    'find_tree_collapse_all_ms': 16,
    'replace_preview_keystroke_p95': 500,
    'usages_response_ms': 500,
    'usages_tree_ms': 100,
    'search_everywhere_open_ms': 100,
    'search_everywhere_files_keystroke_p95': 16,
    'search_everywhere_all_keystroke_p95': 16,
    'search_everywhere_files_results_p95': 16,
    'search_everywhere_all_results_p95': 16,
}
DEBUG_VARS_INFORMATIONAL_ROWS = {'debug_vars_scroll_frame_p95': 10, 'debug_vars_expand_p95': 16}
TEST_TREE_INFORMATIONAL_ROWS = {'test_tree_scroll_frame_p95': 10, 'test_tree_apply_p95': None}
REFACTOR_INFORMATIONAL_ROWS = {
    'code_action_open_ms': 100,
    'code_action_filter_keystroke_p95': 10,
    'code_action_scroll_frame_p95': 10,
    'refactor_preview_open_ms': 500,
    'refactor_preview_scroll_frame_p95': 10,
}
PROBLEMS_TREE_INFORMATIONAL_ROWS = {'problems_tree_scroll_frame_p95': None, 'problems_tree_update_ms': None}
TODO_TREE_INFORMATIONAL_ROWS = dict.fromkeys((
    'todo_tree_first_scan_ms', 'todo_tree_open_to_frame_ms', 'todo_tree_scroll_frame_p95',
    'todo_tree_rss_delta_mb', 'todo_tree_hit_count',
))
CODE_VISION_INFORMATIONAL_ROWS = dict.fromkeys((
    'code_vision_scroll_frame_p95', 'code_vision_scroll_frame_p95_off',
    'code_vision_requests_per_screen', 'code_vision_lens_rows',
))
NAVIGATION_DROPDOWN_INFORMATIONAL_ROWS = {'navigation_dropdown_open_to_frame_ms': None}
DEBUG_BREAKPOINTS_INFORMATIONAL_ROWS = {
    'debug_breakpoints_scroll_frame_p95': 10, 'debug_breakpoints_toggle_p95': 16,
}
HISTORY_INFORMATIONAL_ROWS = {
    'history_list_rebuild_ms': 16,
    'history_list_scroll_frame_p95': 10,
    'recent_changes_filter_ms': 16,
    'history_external_snapshot_ui_ms': 4,
    'history_vcs_snapshot_ms': None,
}
JSON_VALIDATE_INFORMATIONAL_ROWS = {
    'json_validate_p95': 50, 'json_validate_large_p95': 50,
    'json_validate_ui_p95': None, 'json_validate_large_ui_p95': None,
}
DEBUG_CONSOLE_INFORMATIONAL_ROWS = {
    'debug_console_stream_frame_p95': 10, 'debug_console_scroll_frame_p95': 10,
}
AGENT_CHAT_INFORMATIONAL_ROWS = {
    'agent_chat_scroll_frame_p95': 10,
}
AGENT_CHAT_LIMITS = {
    'agent_chat_stream_frame_p95': (10, 'ms'),
    'agent_chat_stream_frames_over_budget': (0, 'frames'),
}
DEBUG_ATTACH_PICKER_INFORMATIONAL_ROWS = {
    'debug_attach_picker_open_ms': 100, 'debug_attach_picker_filter_p95': 16,
}
STRUCTURE_NAV_INFORMATIONAL_ROWS = {
    'structure_window_scroll_frame_p95': 10,
    'structure_window_filter_results_p95': 150,
    'structure_window_apply_ms': 16,
    'structure_nav_keystroke_p95': 10,
    'breadcrumbs_caret_p95': 10,
    'structure_nav_keystroke_delta_p95': 2,
    'call_hierarchy_scroll_frame_p95': 10,
    'call_hierarchy_adopt_ms': 16,
    'call_hierarchy_expand_ms': None,
    'recent_locations_open_ms': 100,
}
INLAY_INFORMATIONAL_ROWS = {'inlay_scroll_frame_p95': 10, 'inlay_keystroke_p95': 10}
EDITOR_VIEW_INFORMATIONAL_ROWS = {
    'wrap_scroll_frame_p95': 10,
    'wrap_keystroke_p95': 10,
    'wrap_rewrap_ms': 16,
    'guides_sticky_scroll_frame_p95': 10,
    'column_block_keystroke_p95': 10,
    'split_scroll_frame_p95': 10,
}
EDIT_ASSIST_INFORMATIONAL_ROWS = {
    'word_expansion_press_p95': 10,
    'word_expansion_exhaust_ms': 100,
    'paste_history_filter_keystroke_p95': 10,
    'paste_history_scroll_frame_p95': 10,
    'move_chooser_filter_keystroke_p95': 10,
}
POWER_SAVE_INFORMATIONAL_ROWS = {
    'power_save_off_keystroke_p95': 10,
    'power_save_on_keystroke_p95': 10,
    'ports_scan_ms': 10,
    'power_save_on_port_scans': None,
}
POSTFIX_INFORMATIONAL_ROWS = dict.fromkeys((
    'postfix_off_reply_to_popup_p50', 'postfix_off_reply_to_popup_p95',
    'postfix_on_reply_to_popup_p50', 'postfix_on_reply_to_popup_p95',
    'postfix_prepare_p50', 'postfix_prepare_p95',
))

SAFE_DELETE_INFORMATIONAL_ROWS = dict.fromkeys((
    'safe_delete_dialog_ready_ms', 'safe_delete_scroll_frame_p95',
))

WEB_INFORMATIONAL_ROWS = {
    'web_css_scroll_frame_p95': None,
    'web_outline_build_ms': None,
    'web_structure_scroll_frame_p95': None,
    'web_stylesheet_index_cold_build_ms': None,
    'web_swatch_scroll_frame_p95': 10,
    'web_swatch_keystroke_p95': 10,
    'web_picker_drag_frame_p95': None,
    'web_tailwind_completion_filter_p95': 50,
    'web_tailwind_completion_scroll_frame_p95': None,
    'web_tag_keystroke_p95': 10,
    'web_emmet_tab_p95': None,
}

FRAMEWORKS_INFORMATIONAL_ROWS = dict.fromkeys((
    'sfc_split_parse_ms', 'sfc_vue_scroll_frame_p95',
    'sfc_vue_keystroke_p95', 'sfc_vue_keystroke_template_p95',
    'vue_structure_build_ms',
    'watchers_save_to_start_ms', 'watchers_console_stream_frame_p95',
    'alias_table_build_ms', 'alias_completion_enumerate_ms',
    'alias_reverse_usages_ms',
    'npm_hints_cacache_cold_ms', 'npm_hints_warm_recompute_ms',
    'npm_hints_keystroke_p95', 'npm_hints_ready_p95',
))


def python_typing_readings(record):
    if record is None:
        return {'python_keystroke_p95': None}
    workload = record.get('python_typing')
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-python-typing requires a completed workload record')
    if workload.get('line_count') != 10_000 or workload.get('discovery') != 'scene-seeded':
        raise RuntimeError('perf-python-typing requires 10,000 lines with discovery disabled')
    samples = workload.get('keystrokes')
    if (not isinstance(samples, list) or len(samples) < 100
            or not all(map(search_timing, samples))):
        raise RuntimeError('python_keystroke_p95 requires at least 100 valid submissions')
    return {'python_keystroke_p95': sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]}


def frameworks_readings(record):
    if record is None:
        return FRAMEWORKS_INFORMATIONAL_ROWS.copy()
    workload = record.get('frameworks')
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-frameworks requires a completed workload record')
    cold = workload.get('cold_ms')
    if workload.get('line_count') != 20_000 or not search_timing(cold):
        raise RuntimeError('perf-frameworks requires a timed cold parse of 20,000 lines')
    readings = {'sfc_split_parse_ms': cold}
    for name, phase, minimum in (
        ('sfc_vue_scroll_frame_p95', 'scroll', 300),
        ('sfc_vue_keystroke_p95', 'script_keys', 100),
        ('sfc_vue_keystroke_template_p95', 'template_keys', 100),
        ('watchers_console_stream_frame_p95', 'watchers_frames', 300),
        ('npm_hints_keystroke_p95', 'npm_keys', 100),
        ('npm_hints_ready_p95', 'npm_ready', 100),
    ):
        if phase == 'npm_ready' and phase not in workload:
            readings[name] = None
            continue
        samples = workload.get(phase)
        if (not isinstance(samples, list) or len(samples) < minimum
                or not all(map(search_timing, samples))):
            raise RuntimeError(f'{name} requires at least {minimum} valid samples')
        readings[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    structure_ms = workload.get('structure_ms')
    if not search_timing(structure_ms):
        raise RuntimeError('vue_structure_build_ms requires a timed Structure build')
    readings['vue_structure_build_ms'] = structure_ms
    watchers_save_ms = workload.get('watchers_save_ms')
    if not search_timing(watchers_save_ms):
        raise RuntimeError('watchers_save_to_start_ms requires a timed watcher launch')
    readings['watchers_save_to_start_ms'] = watchers_save_ms
    for name, field in (
        ('alias_table_build_ms', 'alias_table_ms'),
        ('alias_completion_enumerate_ms', 'alias_enumerate_ms'),
        ('alias_reverse_usages_ms', 'alias_reverse_ms'),
        ('npm_hints_cacache_cold_ms', 'npm_cold_ms'),
        ('npm_hints_warm_recompute_ms', 'npm_warm_ms'),
    ):
        value = workload.get(field)
        if not search_timing(value):
            raise RuntimeError(f'{name} requires a timed workload')
        readings[name] = value
    return readings


RUST_INFORMATIONAL_ROWS = {
    'rust_outline_build_ms': None,
    'rust_structure_adopt_ms': None,
    'rust_structure_filter_p95': 150,
}


def rust_readings(record):
    if record is None:
        return dict.fromkeys(('rust_keystroke_p95', *RUST_INFORMATIONAL_ROWS))
    workload = record.get('rust')
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-rust requires a completed workload record')
    lines = workload.get('line_count')
    if type(lines) is not int or lines < 50_000:
        raise RuntimeError('perf-rust requires at least 50,000 Rust source lines')
    typing = workload.get('typing')
    structure = workload.get('structure')
    readings = {}
    for name, phase, field in (
        ('rust_keystroke_p95', typing, 'submitted_ms'),
        ('rust_structure_filter_p95', structure, 'filter_ms'),
    ):
        samples = phase.get(field) if isinstance(phase, dict) else None
        if (not isinstance(samples, list) or len(samples) < 100
                or not all(map(search_timing, samples))):
            raise RuntimeError(f'{name} requires at least 100 valid samples')
        readings[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    for name, field in (
        ('rust_outline_build_ms', 'outline_build_ms'),
        ('rust_structure_adopt_ms', 'adopt_ms'),
    ):
        duration = structure.get(field)
        if not search_timing(duration):
            raise RuntimeError(f'{name} requires a valid timing')
        readings[name] = duration
    return readings


def prepare_npm_perf_fixture(fixture):
    import runpy

    write_packument = runpy.run_path(
        str(ROOT / 'fixtures/npm-hints-sample/build-cache.py'))['write_packument']
    project = fixture / 'npm-workload'
    project.mkdir()
    names = [f'perf-pkg{index:03}' for index in range(100)]
    manifest = {'name': 'frameworks-npm-perf',
                'description': 'Keystroke sample',
                'dependencies': dict.fromkeys(names, '^1.0.0')}
    (project / 'package.json').write_text(json.dumps(manifest, indent=2) + '\n')
    for index, name in enumerate(names):
        record = {'name': name, 'dist-tags': {'latest': '2.0.0'},
                  'versions': {'1.0.0': {}, '2.0.0': {}}}
        if index == 0:
            record['versions']['2.0.0']['description'] = 'a' * (5 * 1024 * 1024)
        write_packument(record, name, project / '_cacache')


def fold_readings(record):
    if record is None:
        return dict.fromkeys(FOLD_INFORMATIONAL_ROWS)
    fold = record.get('fold')
    if not isinstance(fold, dict) or fold.get('complete') is not True:
        raise RuntimeError('perf-fold requires a completed workload record')
    count = fold.get('initial_fold_count')
    final_count = fold.get('final_fold_count')
    if type(count) is not int or count < 1000 or type(final_count) is not int or final_count != count:
        raise RuntimeError('perf-fold requires an unchanged fold count of at least 1000')
    work = fold.get('typing_work')
    if (not isinstance(work, dict) or type(work.get('map_builds')) is not int or work['map_builds'] != 0
            or type(work.get('edit_visits')) is not int or work['edit_visits'] < 0):
        raise RuntimeError('perf-fold requires typing counters and zero display-map builds')
    values = {}
    for name, field, minimum in [('fold_scroll_frame_p95', 'scroll_ms', 300),
                                 ('fold_keystroke_p95', 'keystroke_ms', 100)]:
        samples = fold.get(field)
        if not isinstance(samples, list) or len(samples) < minimum:
            raise RuntimeError(f'{name} requires at least {minimum} valid submissions')
        if not all(type(value) in (int, float) and 0 <= value <= sys.float_info.max
                   and math.isfinite(value) for value in samples):
            raise RuntimeError(f'{name} has invalid submission timings')
        values[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    return values


def git_readings(record):
    if record is None:
        return dict.fromkeys(GIT_INFORMATIONAL_ROWS)
    git = record.get('git')
    if not isinstance(git, dict) or git.get('complete') is not True:
        raise RuntimeError('perf-git requires a completed workload record')
    for field in ['initial_marker_count', 'final_marker_count']:
        count = git.get(field)
        if type(count) is not int or count < 1000:
            raise RuntimeError('perf-git requires at least 1000 markers before and after typing')
    for field, minimum in [('diff_hunk_count', 1000),
                           ('diff_split_rows', 50000), ('diff_unified_rows', 50000),
                           ('merge_chunk_count', 200)]:
        count = git.get(field)
        if type(count) is not int or count < minimum:
            raise RuntimeError(f'perf-git requires {field} to be at least {minimum}')
    opened = git.get('diff_open_ms')
    if type(opened) not in (int, float) or not 0 <= opened <= sys.float_info.max or not math.isfinite(opened):
        raise RuntimeError('diff_open_ms has invalid timing')
    values = {'diff_open_ms': opened}
    for name, field, minimum in [('marker_keystroke_p95', 'keystroke_ms', 100),
                                 ('marker_recompute_ms', 'recompute_ms', 1),
                                 ('diff_scroll_frame_p95', 'diff_split_scroll_ms', 300),
                                 ('diff_unified_scroll_frame_p95', 'diff_unified_scroll_ms', 300),
                                 ('merge_scroll_frame_p95', 'merge_scroll_ms', 300)]:
        samples = git.get(field)
        if not isinstance(samples, list) or len(samples) < minimum:
            raise RuntimeError(f'{name} requires at least {minimum} valid samples')
        if not all(type(value) in (int, float) and 0 <= value <= sys.float_info.max
                   and math.isfinite(value) for value in samples):
            raise RuntimeError(f'{name} has invalid timings')
        values[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    return values


def git_log_readings(record):
    log = record.get('git_log')
    if not isinstance(log, dict) or log.get('complete') is not True:
        raise RuntimeError('perf-git-log requires a completed workload record')
    if type(log.get('rows')) is not int or log['rows'] != LARGE_LOG_ROWS:
        raise RuntimeError('perf-git-log requires exactly 100000 rows')
    first, total, rss = (log.get(name) for name in ('first_page_ms', 'all_pages_ms', 'rss_delta_mb'))
    if not search_timing(first) or not search_timing(total) or total < first:
        raise RuntimeError('perf-git-log has invalid page timings')
    if type(rss) not in (int, float) or not -sys.float_info.max <= rss <= sys.float_info.max:
        raise RuntimeError('perf-git-log has an invalid RSS delta')
    values = {'log_first_page_ms': first, 'log_all_pages_ms': total, 'log_rss_delta_mb': rss}
    for name, field, minimum in [('log_scroll_frame_p95', 'scroll_ms', 300),
                                 ('log_page_adopt_frame_p95', 'page_adopt_ms', LARGE_LOG_PAGES - 1)]:
        samples = log.get(field)
        if not isinstance(samples, list) or len(samples) < minimum:
            raise RuntimeError(f'{name} requires at least {minimum} valid samples')
        if not all(search_timing(value) for value in samples):
            raise RuntimeError(f'{name} has invalid timings')
        values[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    return values


def search_timing(value):
    return type(value) in (int, float) and 0 <= value <= sys.float_info.max and math.isfinite(value)


def search_readings(record):
    if record is None:
        return dict.fromkeys(SEARCH_INFORMATIONAL_ROWS)
    search = record.get('search')
    if not isinstance(search, dict) or search.get('complete') is not True:
        raise RuntimeError('perf-find-tree requires a completed search workload')
    for field, minimum in [('tree_rows', 5000), ('tree_files', 300)]:
        count = search.get(field)
        if type(count) is not int or count < minimum:
            raise RuntimeError(f'perf-find-tree requires {field} to be at least {minimum}')

    values = {}
    for field in ('first_result_ms', 'search_ms'):
        value = search.get(field)
        if not search_timing(value):
            raise RuntimeError(f'perf-find-tree requires a valid {field}')
        values[f'find_tree_{field}'] = value
    for field, minimum in [('scroll_ms', 50), ('expand_all_ms', 1), ('collapse_all_ms', 1)]:
        samples = search.get(field)
        if not isinstance(samples, list) or len(samples) < minimum or not all(map(search_timing, samples)):
            raise RuntimeError(f'perf-find-tree requires {minimum} valid {field} samples')
        if field == 'scroll_ms':
            values['find_tree_scroll_frame_p95'] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
        else:
            values[f'find_tree_{field}'] = max(samples)
    return values


def replace_preview_readings(record):
    name = 'replace_preview_keystroke_p95'
    if record is None:
        return {name: None}
    search = record.get('search')
    if not isinstance(search, dict) or search.get('complete') is not True:
        raise RuntimeError('perf-replace-preview requires a completed workload')
    count = search.get('tree_rows')
    if type(count) is not int or count < 5000:
        raise RuntimeError('perf-replace-preview requires at least 5000 matches')
    samples = search.get('replace_preview_ms')
    if not isinstance(samples, list) or len(samples) < 20 or not all(map(search_timing, samples)):
        raise RuntimeError('perf-replace-preview requires at least 20 valid preview samples')
    return {name: sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]}


def usages_readings(record):
    names = ('usages_response_ms', 'usages_tree_ms')
    if record is None:
        return dict.fromkeys(names)
    search = record.get('search')
    if not isinstance(search, dict):
        raise RuntimeError('perf-usages requires a search workload record')
    reason = search.get('usages_timeout')
    if reason in ('warm-up hover timed out', 'references request timed out'):
        if (search.get('complete') is not False or search.get('usage_count') != 0
                or any(search.get(key) is not None for key in ('usages_response_ms', 'usages_classify_ms'))):
            raise RuntimeError('perf-usages timeout record contains measured results')
        return {**dict.fromkeys(names), 'usages_timeout': reason}
    if reason is not None or search.get('complete') is not True:
        raise RuntimeError('perf-usages requires a completed workload')
    count = search.get('usage_count')
    if type(count) is not int or count < 100:
        raise RuntimeError('perf-usages requires at least 100 usages')
    response, tree = search.get('usages_response_ms'), search.get('usages_classify_ms')
    if not all(map(search_timing, (response, tree))):
        raise RuntimeError('perf-usages requires valid response and tree timings')
    return dict(zip(names, (response, tree)))


def search_everywhere_readings(record):
    open_row = 'search_everywhere_open_ms'
    sample_rows = {
        'search_everywhere_files_keystroke_p95': 'everywhere_files_ms',
        'search_everywhere_all_keystroke_p95': 'everywhere_all_ms',
        'search_everywhere_files_results_p95': 'everywhere_files_results_ms',
        'search_everywhere_all_results_p95': 'everywhere_all_results_ms',
    }
    if record is None:
        return dict.fromkeys((open_row, *sample_rows))
    search = record.get('search')
    if not isinstance(search, dict) or search.get('complete') is not True:
        raise RuntimeError('perf-search-everywhere requires a completed workload')
    index = search.get('everywhere_index_files')
    if type(index) is not int or index < 1:
        raise RuntimeError('perf-search-everywhere requires a non-empty file index')
    opened = search.get('everywhere_open_ms')
    if not search_timing(opened):
        raise RuntimeError('perf-search-everywhere requires a valid open time')
    values = {open_row: opened}
    for name, field in sample_rows.items():
        samples = search.get(field)
        if not isinstance(samples, list) or len(samples) < 18 or not all(map(search_timing, samples)):
            raise RuntimeError(f'perf-search-everywhere requires at least 18 valid {field} samples')
        values[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    return values


def debug_vars_readings(record):
    if record is None:
        return dict.fromkeys(DEBUG_VARS_INFORMATIONAL_ROWS)
    debug_vars = record.get('debug_vars') if isinstance(record, dict) else None
    if not isinstance(debug_vars, dict) or debug_vars.get('complete') is not True:
        raise RuntimeError('perf-debug-vars requires a completed workload record')
    row_count = debug_vars.get('row_count')
    if type(row_count) is not int or row_count < 5000:
        raise RuntimeError('perf-debug-vars requires at least 5000 rows')
    values = {}
    for name, field, minimum in [('debug_vars_scroll_frame_p95', 'scroll_ms', 300),
                                 ('debug_vars_expand_p95', 'expand_ms', 20)]:
        samples = debug_vars.get(field)
        if not isinstance(samples, list) or len(samples) < minimum:
            raise RuntimeError(f'{name} requires at least {minimum} valid samples')
        if not all(type(value) in (int, float) and 0 <= value <= sys.float_info.max
                   and math.isfinite(value) for value in samples):
            raise RuntimeError(f'{name} has invalid timings')
        values[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    return values


def debug_breakpoints_readings(record):
    if record is None:
        return dict.fromkeys(DEBUG_BREAKPOINTS_INFORMATIONAL_ROWS)
    workload = record.get('debug_breakpoints') if isinstance(record, dict) else None
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-debug-breakpoints requires a completed workload record')
    for field, minimum, label in [('breakpoint_count', 5000, 'breakpoints'),
                                  ('file_count', 200, 'files')]:
        count = workload.get(field)
        if type(count) is not int or count < minimum:
            raise RuntimeError(f'perf-debug-breakpoints requires at least {minimum} {label}')
    values = {}
    for name, field, minimum in [('debug_breakpoints_scroll_frame_p95', 'scroll_ms', 300),
                                 ('debug_breakpoints_toggle_p95', 'toggle_ms', 20)]:
        samples = workload.get(field)
        if not isinstance(samples, list) or len(samples) < minimum:
            raise RuntimeError(f'{name} requires at least {minimum} valid samples')
        if not all(map(search_timing, samples)):
            raise RuntimeError(f'{name} has invalid timings')
        values[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    return values


def debug_console_readings(record):
    if record is None:
        return dict.fromkeys(DEBUG_CONSOLE_INFORMATIONAL_ROWS)
    workload = record.get('debug_console') if isinstance(record, dict) else None
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-debug-console requires a completed workload record')
    for field, minimum in [('row_count', 10_000), ('object_entries', 50)]:
        count = workload.get(field)
        if type(count) is not int or count < minimum:
            raise RuntimeError(f'perf-debug-console requires at least {minimum} {field}')
    rebuilds = workload.get('index_rebuilds_streaming')
    if type(rebuilds) is not int or not 0 <= rebuilds <= workload['object_entries']:
        raise RuntimeError('perf-debug-console requires at most one index rebuild per object entry')
    values = {}
    for name, field, minimum in [('debug_console_stream_frame_p95', 'stream_ms', 200),
                                 ('debug_console_scroll_frame_p95', 'scroll_ms', 300)]:
        samples = workload.get(field)
        if not isinstance(samples, list) or len(samples) < minimum:
            raise RuntimeError(f'{name} requires at least {minimum} valid samples')
        if not all(map(search_timing, samples)):
            raise RuntimeError(f'{name} has invalid timings')
        values[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    return values


def agent_chat_readings(record):
    if record is None:
        return dict.fromkeys(AGENT_CHAT_INFORMATIONAL_ROWS.keys() | AGENT_CHAT_LIMITS.keys())
    workload = record.get('agent_chat') if isinstance(record, dict) else None
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-agent-chat requires a completed workload record')
    for field, minimum in [('item_count', 500), ('coloured_tail_samples', 1)]:
        count = workload.get(field)
        if type(count) is not int or count < minimum:
            raise RuntimeError(f'perf-agent-chat requires at least {minimum} {field}')
    for field in ('render_thread_parses', 'render_thread_highlights'):
        count = workload.get(field)
        if type(count) is not int or count != 0:
            raise RuntimeError(f'perf-agent-chat requires zero {field}')
    if workload.get('tail_follow_held') is not True:
        raise RuntimeError('perf-agent-chat requires tail_follow_held throughout streaming')
    values = {}
    for name, field, minimum in [('agent_chat_stream_frame_p95', 'stream_ms', 200),
                                 ('agent_chat_scroll_frame_p95', 'scroll_ms', 300)]:
        samples = workload.get(field)
        if not isinstance(samples, list) or len(samples) < minimum:
            raise RuntimeError(f'{name} requires at least {minimum} valid samples')
        if not all(map(search_timing, samples)):
            raise RuntimeError(f'{name} has invalid timings')
        values[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    over_budget = workload.get('stream_frames_over_budget')
    if type(over_budget) is not int or over_budget < sum(ms > 16.7 for ms in workload['stream_ms']):
        raise RuntimeError('perf-agent-chat has an invalid stream_frames_over_budget count')
    values['agent_chat_stream_frames_over_budget'] = over_budget
    return values


def debug_attach_picker_readings(record):
    if record is None:
        return dict.fromkeys(DEBUG_ATTACH_PICKER_INFORMATIONAL_ROWS)
    workload = record.get('debug_attach_picker') if isinstance(record, dict) else None
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-debug-attach-picker requires a completed workload record')
    count = workload.get('row_count')
    if type(count) is not int or count < 5_000:
        raise RuntimeError('perf-debug-attach-picker requires at least 5000 process rows')
    opened = workload.get('open_ms')
    samples = workload.get('filter_ms')
    if not isinstance(samples, list) or len(samples) < 20:
        raise RuntimeError('perf-debug-attach-picker requires at least 20 filter samples')
    if not search_timing(opened) or not all(map(search_timing, samples)):
        raise RuntimeError('perf-debug-attach-picker has invalid timings')
    return {
        'debug_attach_picker_open_ms': opened,
        'debug_attach_picker_filter_p95': sorted(samples)[(len(samples) * 95 + 99) // 100 - 1],
    }


def structure_nav_readings(record):
    if record is None:
        return dict.fromkeys(STRUCTURE_NAV_INFORMATIONAL_ROWS)
    workload = record.get('structure_nav') if isinstance(record, dict) else None
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-structure-nav requires a completed workload record')
    count = workload.get('symbol_count')
    if type(count) is not int or count < 50000:
        raise RuntimeError('perf-structure-nav requires at least 50000 symbols')
    apply = workload.get('apply_ms')
    if not search_timing(apply):
        raise RuntimeError('structure_window_apply_ms has an invalid timing')
    values = {'structure_window_apply_ms': apply}
    for field, minimum, label in [
        ('call_hierarchy_count', 5000, 'caller rows'),
        ('recent_locations_count', 50, 'recent locations'),
        ('recent_locations_disk_count', 25, 'snippets from disk'),
    ]:
        count = workload.get(field)
        if type(count) is not int or count < minimum:
            raise RuntimeError(f'perf-structure-nav requires at least {minimum} {label}')
    for field in ['call_hierarchy_adopt_ms', 'recent_locations_open_ms']:
        timing = workload.get(field)
        if not search_timing(timing):
            raise RuntimeError(f'{field} has an invalid timing')
        values[field] = timing
    values['call_hierarchy_expand_ms'] = None
    for name, field, minimum in [
        ('structure_window_scroll_frame_p95', 'scroll_ms', 300),
        ('structure_window_filter_results_p95', 'filter_ms', 100),
        ('structure_nav_keystroke_p95', 'typing_ms', 100),
        ('breadcrumbs_caret_p95', 'caret_ms', 100),
        ('structure_nav_keystroke_delta_p95', 'baseline_ms', 100),
        ('call_hierarchy_scroll_frame_p95', 'call_hierarchy_scroll_ms', 300),
    ]:
        samples = workload.get(field)
        if not isinstance(samples, list) or len(samples) < minimum:
            raise RuntimeError(f'{name} requires at least {minimum} valid samples')
        if not all(map(search_timing, samples)):
            raise RuntimeError(f'{name} has invalid timings')
        values[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    delta = 'structure_nav_keystroke_delta_p95'
    values[delta] = values['structure_nav_keystroke_p95'] - values[delta]
    return values


def inlay_readings(record):
    if record is None:
        return dict.fromkeys(INLAY_INFORMATIONAL_ROWS)
    workload = record.get('inlay') if isinstance(record, dict) else None
    return inline_readings(workload, 'inlay', 'perf-inlay')


def inline_readings(workload, prefix, scenario, *, swatches=False):
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError(f'{scenario} requires a completed workload record')
    values = {}
    for name, phase, minimum in [
        (f'{prefix}_scroll_frame_p95', 'scroll', 300),
        (f'{prefix}_keystroke_p95', 'keystrokes', 100),
    ]:
        samples = workload.get(phase)
        if not isinstance(samples, list) or len(samples) < minimum:
            raise RuntimeError(f'{name} requires at least {minimum} samples')
        timings = []
        for sample in samples:
            if not isinstance(sample, dict):
                raise RuntimeError(f'{name} has an invalid sample')
            visible = sample.get('visible_hints')
            shaped = sample.get('shaped_labels')
            ms = sample.get('ms')
            if (type(visible) is not int or visible <= 0 or type(shaped) is not int
                    or not 0 <= shaped <= visible or (swatches and shaped != 0)
                    or not search_timing(ms)):
                raise RuntimeError(f'{name} has an invalid sample')
            timings.append(ms)
        values[name] = sorted(timings)[(len(timings) * 95 + 99) // 100 - 1]
    return values


def editor_view_readings(record):
    if record is None:
        return dict.fromkeys(EDITOR_VIEW_INFORMATIONAL_ROWS)
    workload = record.get('editor_view') if isinstance(record, dict) else None
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-editor-view requires a completed workload record')
    wrapped_rows = workload.get('wrapped_rows')
    if type(wrapped_rows) is not int or wrapped_rows < 1:
        raise RuntimeError('wrap_rewrap_ms requires continuation rows before rewrap')
    rewrap = workload.get('wrap_rewrap_ms')
    if not search_timing(rewrap):
        raise RuntimeError('wrap_rewrap_ms has an invalid timing')
    values = {'wrap_rewrap_ms': rewrap}
    for name, field, minimum in [
        ('wrap_scroll_frame_p95', 'wrap_scroll_ms', 300),
        ('wrap_keystroke_p95', 'wrap_keystroke_ms', 100),
        ('guides_sticky_scroll_frame_p95', 'guides_sticky_scroll_ms', 300),
        ('column_block_keystroke_p95', 'column_block_keystroke_ms', 100),
        ('split_scroll_frame_p95', 'split_scroll_ms', 300),
    ]:
        samples = workload.get(field)
        if not isinstance(samples, list) or len(samples) < minimum:
            raise RuntimeError(f'{name} requires at least {minimum} valid samples')
        if not all(map(search_timing, samples)):
            raise RuntimeError(f'{name} has invalid timings')
        values[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    return values


def history_readings(record):
    if record is None:
        return dict.fromkeys(HISTORY_INFORMATIONAL_ROWS)
    workload = record.get('history') if isinstance(record, dict) else None
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-history requires a completed workload record')
    for field, count in [('revision_count', 5000), ('event_count', 10000),
                         ('external_change_count', 5000), ('vcs_file_count', 1000)]:
        actual = workload.get(field)
        if type(actual) is not int or actual != count:
            raise RuntimeError(f'perf-history requires {field} of {count}')
    values = {}
    for name, field, minimum in [('history_list_rebuild_ms', 'rebuild_ms', 20),
                                 ('history_list_scroll_frame_p95', 'scroll_ms', 300),
                                 ('recent_changes_filter_ms', 'filter_ms', 20),
                                 ('history_external_snapshot_ui_ms', 'external_ui_ms', 20)]:
        samples = workload.get(field)
        if not isinstance(samples, list) or len(samples) < minimum:
            raise RuntimeError(f'{name} requires at least {minimum} valid samples')
        if not all(map(search_timing, samples)):
            raise RuntimeError(f'{name} has invalid timings')
        values[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    vcs = workload.get('vcs_ms')
    if not search_timing(vcs):
        raise RuntimeError('history_vcs_snapshot_ms requires a valid timing')
    values['history_vcs_snapshot_ms'] = vcs
    return values


def edit_assist_readings(record):
    if record is None:
        return dict.fromkeys(EDIT_ASSIST_INFORMATIONAL_ROWS)
    workload = record.get('edit_assist') if isinstance(record, dict) else None
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-edit-assist requires a completed workload record')
    for field, expected, description in [
        ('history_entries', 2000, '2000 history entries'),
        ('history_entry_bytes', 65536, 'history entries of 65536 bytes each'),
        ('chooser_files', 4999, '4999 chooser files'),
    ]:
        count = workload.get(field)
        if type(count) is not int or count != expected:
            raise RuntimeError(f'perf-edit-assist requires {description}')
    exhaust = workload.get('word_expansion_exhaust_ms')
    if not search_timing(exhaust):
        raise RuntimeError('word_expansion_exhaust_ms has an invalid timing')
    values = {'word_expansion_exhaust_ms': exhaust}
    for name, field, minimum in [
        ('word_expansion_press_p95', 'word_expansion_press_ms', 100),
        ('paste_history_filter_keystroke_p95', 'paste_history_filter_ms', 100),
        ('paste_history_scroll_frame_p95', 'paste_history_scroll_ms', 300),
        ('move_chooser_filter_keystroke_p95', 'move_chooser_filter_ms', 100),
    ]:
        samples = workload.get(field)
        if not isinstance(samples, list) or len(samples) < minimum:
            raise RuntimeError(f'{name} requires at least {minimum} valid samples')
        if not all(map(search_timing, samples)):
            raise RuntimeError(f'{name} has invalid timings')
        values[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    return values


def power_save_readings(record):
    if record is None:
        return dict.fromkeys(POWER_SAVE_INFORMATIONAL_ROWS)
    workload = record.get('power_save') if isinstance(record, dict) else None
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-power-save requires a completed workload record')
    off_scans = workload.get('off_port_scans')
    if type(off_scans) is not int or off_scans < 1:
        raise RuntimeError('perf-power-save requires at least one port scan with Power Save off')
    on_scans = workload.get('on_port_scans')
    if type(on_scans) is not int or on_scans != 0:
        raise RuntimeError('perf-power-save requires zero port scans with Power Save on')
    scan_ms = workload.get('ports_scan_ms')
    if not search_timing(scan_ms):
        raise RuntimeError('ports_scan_ms has an invalid timing')
    values = {'ports_scan_ms': scan_ms, 'power_save_on_port_scans': on_scans}
    for mode in ('off', 'on'):
        name = f'power_save_{mode}_keystroke_p95'
        samples = workload.get(f'{mode}_keystrokes')
        if not isinstance(samples, list) or len(samples) != 100:
            raise RuntimeError(f'{name} requires exactly 100 samples')
        if not all(map(search_timing, samples)):
            raise RuntimeError(f'{name} has an invalid timing')
        values[name] = sorted(samples)[94]
    return values


def postfix_readings(record):
    if record is None:
        return dict.fromkeys(POSTFIX_INFORMATIONAL_ROWS)
    workload = record.get('postfix') if isinstance(record, dict) else None
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-postfix requires a completed workload record')
    values = {}
    for field, name in (('off_reply_to_popup', 'off_reply_to_popup'),
                        ('on_reply_to_popup', 'on_reply_to_popup'),
                        ('prepared', 'prepare')):
        samples = workload.get(field)
        if not isinstance(samples, list) or len(samples) != 20:
            raise RuntimeError(f'postfix {field} requires exactly 20 samples')
        if not all(map(search_timing, samples)):
            raise RuntimeError(f'postfix {field} has an invalid timing')
        ordered = sorted(samples)
        values[f'postfix_{name}_p50'] = ordered[9]
        values[f'postfix_{name}_p95'] = ordered[18]
    return values


def safe_delete_readings(record):
    if record is None:
        return dict.fromkeys(SAFE_DELETE_INFORMATIONAL_ROWS)
    workload = record.get('safe_delete') if isinstance(record, dict) else None
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-safe-delete requires a completed workload record')
    if workload.get('usages') != 5000:
        raise RuntimeError('perf-safe-delete requires 5,000 classified usages')
    ready = workload.get('dialog_ready_ms')
    frames = workload.get('scroll_ms')
    if not search_timing(ready):
        raise RuntimeError('perf-safe-delete requires a submitted dialog timing')
    if not isinstance(frames, list) or len(frames) != 32 or not all(map(search_timing, frames)):
        raise RuntimeError('perf-safe-delete requires exactly 32 valid submitted scroll timings')
    return {
        'safe_delete_dialog_ready_ms': ready,
        'safe_delete_scroll_frame_p95': sorted(frames)[30],
    }


def web_readings(record):
    if record is None:
        return dict.fromkeys(WEB_INFORMATIONAL_ROWS)
    files = record.get('files', [])
    if not any(Path(file['path']).parts[-2:] == ('perf', 'large.css')
               and search_timing(file.get('coloured')) for file in files):
        raise RuntimeError('perf-web requires a submitted highlighted frame for perf/large.css')
    samples = record.get('scroll_samples')
    name = 'web_css_scroll_frame_p95'
    if not isinstance(samples, list) or len(samples) < 300:
        raise RuntimeError(f'{name} requires at least 300 submitted scroll frames')
    if not all(map(search_timing, samples)):
        raise RuntimeError(f'{name} has invalid submission timings')
    readings = {name: sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]}
    web = record.get('web')
    if not isinstance(web, dict) or web.get('structure_rows') != 20000:
        raise RuntimeError('perf-web requires a Structure list with 20,000 rows')
    if not search_timing(web.get('outline_build_ms')):
        raise RuntimeError('perf-web requires a measured outline build')
    scroll = web.get('structure_scroll_frames')
    if not isinstance(scroll, list) or len(scroll) < 300 or not all(map(search_timing, scroll)):
        raise RuntimeError('perf-web requires at least 300 valid submitted Structure scroll frames')
    if web.get('cold_index_copies') != 3 or not search_timing(web.get('cold_index_build_ms')):
        raise RuntimeError('perf-web requires a cold index build on three fixture copies')
    readings['web_outline_build_ms'] = web['outline_build_ms']
    readings['web_structure_scroll_frame_p95'] = sorted(scroll)[(len(scroll) * 95 + 99) // 100 - 1]
    readings['web_stylesheet_index_cold_build_ms'] = web['cold_index_build_ms']
    readings.update(inline_readings(web.get('swatches'), 'web_swatch', 'perf-web', swatches=True))
    drag = web.get('picker_drag_frames')
    if not isinstance(drag, list) or len(drag) < 300:
        raise RuntimeError('perf-web requires at least 300 submitted picker drag frames')
    if not all(isinstance(frame, dict) and search_timing(frame.get('ms'))
               and type(frame.get('edits')) is int and frame['edits'] == 1 for frame in drag):
        raise RuntimeError('perf-web requires valid drag timings and one picker edit per frame')
    timings = sorted(frame['ms'] for frame in drag)
    readings['web_picker_drag_frame_p95'] = timings[(len(timings) * 95 + 99) // 100 - 1]
    phases = record.get('completion_phases')
    phase = phases[1] if isinstance(phases, list) and len(phases) == 2 else None
    if not isinstance(phase, dict) or phase.get('complete') is not True or phase.get('item_count') != 20000:
        raise RuntimeError('perf-web requires a filtered Tailwind completion list with 20,000 items')
    samples = phase.get('samples')
    if not isinstance(samples, list) or len(samples) < 100 or phase.get('popup_visible_frames') != len(samples):
        raise RuntimeError('perf-web requires at least 100 visible filtered Tailwind completion frames')
    if not all(isinstance(sample, dict) and search_timing(sample.get('ms'))
               and type(sample.get('revision')) is int for sample in samples):
        raise RuntimeError('perf-web requires valid Tailwind filter timings and revisions')
    revisions = [sample['revision'] for sample in samples]
    if revisions != phase.get('expected_revisions') or any(a >= b for a, b in zip(revisions, revisions[1:])):
        raise RuntimeError('perf-web requires a distinct submitted frame for each Tailwind filter revision')
    timings = sorted(sample['ms'] for sample in samples)
    readings['web_tailwind_completion_filter_p95'] = timings[(len(timings) * 95 + 99) // 100 - 1]
    scroll = web.get('tailwind_completion_scroll_frames')
    if not isinstance(scroll, list) or len(scroll) < 300 or not all(map(search_timing, scroll)):
        raise RuntimeError('perf-web requires at least 300 submitted Tailwind completion scroll frames')
    timings = sorted(scroll)
    readings['web_tailwind_completion_scroll_frame_p95'] = timings[(len(timings) * 95 + 99) // 100 - 1]
    tags = web.get('tag_keystrokes')
    if not isinstance(tags, list) or len(tags) != 100 or not all(map(search_timing, tags)):
        raise RuntimeError('perf-web requires 100 valid submitted HTML tag keystrokes')
    readings['web_tag_keystroke_p95'] = sorted(tags)[94]
    tabs = web.get('emmet_tabs')
    if not isinstance(tabs, list) or len(tabs) != 100 or not all(map(search_timing, tabs)):
        raise RuntimeError('perf-web requires 100 valid submitted Emmet Tabs')
    readings['web_emmet_tab_p95'] = sorted(tabs)[94]
    return readings


def test_tree_readings(record):
    if record is None:
        return dict.fromkeys(TEST_TREE_INFORMATIONAL_ROWS)
    test_tree = record.get('test_tree') if isinstance(record, dict) else None
    if not isinstance(test_tree, dict) or test_tree.get('complete') is not True:
        raise RuntimeError('perf-test-tree requires a completed workload record')
    for field, minimum, label in [('test_count', 5000, 'tests'), ('file_count', 200, 'files')]:
        count = test_tree.get(field)
        if type(count) is not int or count < minimum:
            raise RuntimeError(f'perf-test-tree requires at least {minimum} {label}')
    values = {}
    for name, field, minimum in [('test_tree_scroll_frame_p95', 'scroll_ms', 300),
                                 ('test_tree_apply_p95', 'apply_ms', 50)]:
        samples = test_tree.get(field)
        if not isinstance(samples, list) or len(samples) < minimum:
            raise RuntimeError(f'{name} requires at least {minimum} valid samples')
        if not all(type(value) in (int, float) and 0 <= value <= sys.float_info.max
                   and math.isfinite(value) for value in samples):
            raise RuntimeError(f'{name} has invalid timings')
        values[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    return values


def refactor_readings(record):
    if record is None:
        return dict.fromkeys(REFACTOR_INFORMATIONAL_ROWS)
    refactor = record.get('refactor') if isinstance(record, dict) else None
    if not isinstance(refactor, dict) or refactor.get('complete') is not True:
        raise RuntimeError('perf-refactor requires a completed workload record')
    for field, minimum in [('action_count', 5_000), ('preview_edit_count', 10_000),
                           ('preview_file_count', 500)]:
        count = refactor.get(field)
        if type(count) is not int or count < minimum:
            raise RuntimeError(f'perf-refactor requires {field} to be at least {minimum}')
    values = {}
    for name in ('code_action_open_ms', 'refactor_preview_open_ms'):
        timing = refactor.get(name)
        if not search_timing(timing):
            raise RuntimeError(f'{name} has invalid timing')
        values[name] = timing
    for name, field, minimum in [
            ('code_action_filter_keystroke_p95', 'code_action_filter_ms', 100),
            ('code_action_scroll_frame_p95', 'code_action_scroll_ms', 300),
            ('refactor_preview_scroll_frame_p95', 'refactor_preview_scroll_ms', 300)]:
        samples = refactor.get(field)
        if not isinstance(samples, list) or len(samples) < minimum or not all(map(search_timing, samples)):
            raise RuntimeError(f'{name} requires at least {minimum} valid samples')
        values[name] = sorted(samples)[(len(samples) * 95 + 99) // 100 - 1]
    return values


def json_validate_readings(record):
    if record is None:
        return dict.fromkeys(JSON_VALIDATE_INFORMATIONAL_ROWS)
    workload = record.get('json_validate') if isinstance(record, dict) else None
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError('perf-json-validate requires a completed workload record')
    lines, large_bytes = workload.get('lines'), workload.get('large_bytes')
    if (type(lines) is not int or lines < 5000 or type(large_bytes) is not int
            or not 2 * 1024 * 1024 < large_bytes < 3 * 1024 * 1024):
        raise RuntimeError('perf-json-validate requires both the 5000-line and the large fixture')
    values = {}
    for fixture, prefix in [('normal', 'json_validate'), ('large', 'json_validate_large')]:
        samples = workload.get(fixture)
        if not isinstance(samples, list) or len(samples) != 20 or not all(isinstance(s, dict) for s in samples):
            raise RuntimeError(f'perf-json-validate requires 20 samples from the {fixture} fixture')
        for field, row in [('elapsed_ms', f'{prefix}_p95'), ('ui_ms', f'{prefix}_ui_p95')]:
            series = [sample.get(field) for sample in samples]
            if not all(map(search_timing, series)):
                raise RuntimeError(f'{row} has invalid timings')
            values[row] = sorted(series)[(len(series) * 95 + 99) // 100 - 1]
    return values


def completion_readings(record):
    def malformed(message):
        raise RuntimeError('malformed completion record: ' + message)

    def numbers(samples):
        if not isinstance(samples, list) or any(
                type(value) not in (int, float) or value > sys.float_info.max or not math.isfinite(value) or value < 0
                for value in samples):
            malformed('samples must be finite nonnegative numbers')
        return sorted(samples)

    if not isinstance(record, dict):
        malformed('expected an object')
    phases = record.get('completion_phases')
    if not isinstance(phases, list) or len(phases) != 2:
        malformed('requires two separate phases')
    values = {}
    for index, name in enumerate(['completion_keystroke_p95', 'completion_filter_p95']):
        phase = phases[index]
        if not isinstance(phase, dict):
            malformed('phase must be an object')
        count = phase.get('item_count')
        if type(count) is not int:
            malformed('item count must be an integer')
        if count < 1000:
            raise RuntimeError('completion phase requires at least 1000 underlying items')
        samples = phase.get('samples')
        if not isinstance(samples, list):
            malformed('phase samples must be an array')
        if len(samples) < 100:
            raise RuntimeError('completion phase requires at least 100 samples')
        expected = phase.get('expected_revisions')
        if (not isinstance(expected, list) or len(expected) != len(samples)
                or any(type(revision) is not int or revision < 1 for revision in expected)):
            malformed('missing or invalid expected revisions')
        revisions, durations = [], []
        for sample in samples:
            if not isinstance(sample, dict) or type(sample.get('revision')) is not int:
                malformed('each sample requires a query revision')
            revisions.append(sample['revision'])
            durations.append(sample.get('ms'))
        durations = numbers(durations)
        if (any(left >= right for left, right in zip(expected, expected[1:]))
                or revisions != expected):
            raise RuntimeError('completion samples have duplicate or wrong query revisions')
        visible = phase.get('popup_visible_frames')
        if type(visible) is not int or visible < 0 or visible > len(samples):
            malformed('invalid popup-visible frame count')
        if visible < .9 * len(samples) or (index == 1 and visible != len(samples)):
            raise RuntimeError('completion phase requires a visible popup on sampled frames (at least 90 percent for keystrokes)')
        if phase.get('complete') is not True:
            raise RuntimeError('completion phase is incomplete')
        if index == 1 and durations[-1] > 1000:
            raise RuntimeError('completion filter sample exceeded its 1 second deadline')
        values[name] = durations[(len(durations) * 95 + 99) // 100 - 1]
    failure = record.get('completion_informational_failure')
    statuses = {}
    for name in COMPLETION_INFORMATIONAL_ROWS:
        try:
            samples = numbers(record.get(name, []))
        except RuntimeError:
            statuses[name] = 'FAILED (invalid informational samples)'
        else:
            if samples:
                values[name] = max(samples)
            else:
                statuses[name] = f'FAILED ({failure})' if failure else 'NOT MEASURED'
    if statuses:
        values['completion_informational_statuses'] = statuses
    return values


def readings(large, sample, tree, files=(), memory=(), busy=None, palette=None, carets=None, find=None, lsp=None, completion=None):
    values = {}
    if completion is not None:
        values.update(completion_readings(completion))
    if lsp is not None:
        phases = lsp.get('language_phases', [])
        for index, name in enumerate(['signature_keystroke_p95', 'usage_keystroke_p95', 'usage_kept_keystroke_p95']):
            samples = sorted(phases[index].get('samples', [])) if index < len(phases) else []
            if len(samples) < 100:
                raise RuntimeError('language phase ' + name + ' requires at least 100 samples')
            values[name] = samples[(len(samples) * 95 + 99) // 100 - 1]
        visible = phases[0].get('popup_visible_frames', 0)
        if visible < .9 * len(phases[0]['samples']) or visible > len(phases[0]['samples']):
            raise RuntimeError('signature phase requires a visible popup on at least 90 percent of sampled frames')
        counts = phases[1].get('range_counts', [])
        if len(counts) != 2 or min(counts) < 1000:
            raise RuntimeError('usage phase requires at least 1000 ranges for each of two identifiers')
        if phases[1].get('request_count', 0) < len(phases[1]['samples']):
            raise RuntimeError('usage phase has fewer requests than keys')
        symbol_phases = lsp.get('symbol_phases')
        if symbol_phases is not None:
            if len(symbol_phases) != 2:
                raise RuntimeError('missing workspace symbol phase')
            if symbol_phases[0].get('symbol_count', 0) <= 0:
                raise RuntimeError('structure phase requires a non-zero symbol count')
            for phase, field, name in [(0, 'result_samples', 'structure_results_p95'),
                                       (1, 'samples', 'symbol_keystroke_p95')]:
                samples = sorted(symbol_phases[phase].get(field, []))
                if len(samples) < 100:
                    raise RuntimeError(name + ' requires at least 100 samples')
                values[name] = samples[(len(samples) * 95 + 99) // 100 - 1]
            samples = sorted(symbol_phases[1].get('result_samples', []))
            if not samples:
                raise RuntimeError('workspace symbol phase requires result samples')
            values['workspace_symbol_results_p95'] = samples[(len(samples) * 95 + 99) // 100 - 1]
            if lsp.get('structure_open_ms') is None:
                raise RuntimeError('missing structure_open_ms')
            values['structure_open_ms'] = lsp['structure_open_ms']
        for name in ['signature_show_ms', 'usage_apply_ms', 'usage_response_ms']:
            samples = lsp.get(name, [])
            if not samples:
                raise RuntimeError('missing language informational reading: ' + name)
            values[name] = max(samples)
        reason = lsp.get('hover_not_run_reason')
        if reason:
            values['hover_not_run_reason'] = reason
        else:
            for name in ['hover_show_ms', 'hover_show_large_ms']:
                if lsp.get(name) is None:
                    raise RuntimeError('missing language informational reading: ' + name)
                values[name] = lsp[name]
            frames = lsp.get('hover_sweep_frames', [])
            if len(frames) < 200 or lsp.get('hover_sweep_points', 0) < 200:
                raise RuntimeError('hover sweep requires 200 actual pointer inputs and submitted frames')
            values['hover_sweep_frame_max'] = max(frames)
    if carets is not None:
        phases = carets.get('caret_phases', [])
        if not phases or len(phases[0].get('samples', [])) < 100:
            raise RuntimeError('multi-caret gated phase requires at least 100 samples')
        if phases[0].get('selection_count') != 100:
            raise RuntimeError('multi-caret gated phase requires 100 live selections')
        for index, name in enumerate(['multi_caret_keystroke_p95',
                                     'occurrence_caret_keystroke_p95',
                                     'capped_caret_keystroke_p95']):
            samples = sorted(phases[index].get('samples', [])) if index < len(phases) else []
            if samples:
                values[name] = samples[(len(samples) * 95 + 99) // 100 - 1]
    if large and sample:
        for value in [large, sample]:
            if value['interactive'] is None or value['root_frame'] is None:
                raise RuntimeError('interactive mark requires submitted root rows and handled input')
        values.update(folder_interactive=large['interactive'],
                      folder_over_sample=large['interactive'] - sample['interactive'],
                      folder_listings_before_interactive=large['listings_before_interactive'])
        idle = lambda value: next(m['resident_mb'] for m in value['memory'] if m['name'] == 'interactive')
        values.update(idle_resident=idle(large), idle_resident_over_sample=idle(large) - idle(sample))
    if tree:
        listing = [l for l in tree['listings'] if l['path'].endswith('/tests/baselines/reference')]
        if len(listing) != 1 or listing[0]['entries'] < 10000 or listing[0]['visible'] is None:
            raise RuntimeError('huge directory must be listed once with real rows submitted')
        frames = sorted(tree['scroll_samples'])
        if len(frames) < 2 or not tree['scroll_ticks'] or not tree['input_samples']:
            raise RuntimeError('scroll / loading-input samples are absent')
        values.update(huge_directory_expand=listing[0]['visible'] - listing[0]['requested'],
                      input_frame_max=max(tree['input_samples']), scroll_frame_p95=frames[(len(frames) * 95 + 99) // 100 - 1],
                      scroll_frame_max=max(frames),
                      scroll_ticks_missed=100 * tree['scroll_ticks_missed'] / tree['scroll_ticks'])
    for name, file in files:
        timings = file['files']
        if len(timings) != 1 or timings[0]['text'] is None:
            raise RuntimeError('file open requires its first submitted text frame')
        values[name + '_open'] = timings[0]['text'] - timings[0]['requested']
        if name in {'checker', 'typescript'}:
            if timings[0]['coloured'] is None:
                raise RuntimeError('syntax viewport requires its first submitted coloured frame')
            values[name + '_coloured'] = timings[0]['coloured'] - timings[0]['requested']
    if busy:
        if not busy.get('lsp_progress'):
            raise RuntimeError('busy-server scenario requires work-done progress')
        if busy.get('lsp_memory_limit_mb') is None:
            raise RuntimeError('busy-server scenario requires a server memory limit')
        window = busy.get('scroll_window')
        if not window or not any(start < window[1] and (end is None or end > window[0])
                                 for start, end in busy.get('definition_requests', [])):
            raise RuntimeError('busy-server scenario requires a pending definition during scroll')
        values['tsserver_memory_default'] = busy['lsp_memory_limit_mb']
    scrolls = [value for value in [tree, *(v for _, v in files), busy] if value]
    if scrolls:
        for value in scrolls:
            frames = sorted(value['scroll_samples'])
            if len(frames) < 2 or not value['scroll_ticks'] or not value['input_samples']:
                raise RuntimeError('file scroll / loading-input samples are absent')
        values['scroll_frame_p95'] = max(sorted(v['scroll_samples'])[(len(v['scroll_samples']) * 95 + 99) // 100 - 1] for v in scrolls)
        values['scroll_frame_max'] = max(max(v['scroll_samples']) for v in scrolls)
        values['scroll_ticks_missed'] = max(100 * v['scroll_ticks_missed'] / v['scroll_ticks'] for v in scrolls)
        values['input_frame_max'] = max(max(v['input_samples']) for v in scrolls)
    if memory:
        source, performance = memory
        def mark(value, name, field='resident_mb'):
            matches = [m for m in value['memory'] if m['name'] == name]
            if len(matches) != 1:
                raise RuntimeError('memory mark missing or duplicated: ' + name)
            reading = matches[0].get(field)
            if reading is None:
                raise RuntimeError(f'memory mark missing {field}: {name}')
            return reading
        values.update(source_tabs_resident=mark(source, 'source-tabs'),
                      performance_tabs_resident=mark(performance, 'performance-tabs'),
                      closed_tabs_resident_over_idle=mark(source, 'closed-tabs') - mark(source, 'interactive'),
                      closed_tabs_footprint_over_idle=mark(source, 'closed-tabs', 'footprint_mb')
                      - mark(source, 'interactive', 'footprint_mb'))
    if palette is not None:
        for phase in ['palette', 'quick_open']:
            samples = sorted(palette.get(phase + '_keystroke_samples', []))
            if len(samples) < 100:
                raise RuntimeError(f'{phase} picker phase requires at least 100 submitted keystroke samples')
            values[phase + '_keystroke_p95'] = samples[(len(samples) * 95 + 99) // 100 - 1]
        samples = sorted(palette.get('quick_open_results_samples', []))
        if len(samples) < 100:
            raise RuntimeError('quick_open picker phase requires at least 100 applied result samples')
        values['quick_open_results_p95'] = samples[(len(samples) * 95 + 99) // 100 - 1]
    if find is not None:
        phases = find.get('find_phases', [])
        if len(phases) != 3:
            raise RuntimeError('find requires three separate phases')
        for index, (field, name) in enumerate([
                ('keystroke_samples', 'find_keystroke_p95'),
                ('result_samples', 'find_results_p95'),
                ('keystroke_samples', 'find_open_editor_keystroke_p95')]):
            samples = sorted(phases[index].get(field, []))
            if len(samples) < 100:
                raise RuntimeError(f'find phase {index + 1} requires at least 100 samples')
            if index > 0 and phases[index].get('match_count', 0) <= 0:
                raise RuntimeError(f'find result phase {index + 1} requires a non-zero match count')
            values[name] = samples[(len(samples) * 95 + 99) // 100 - 1]
        samples = sorted(find.get('find_huge_results_samples', []))
        if len(samples) < 100 or find.get('find_huge_match_count', 0) <= 0:
            raise RuntimeError('huge find results require 100 samples and a non-zero match count')
        values['find_results_huge_p95'] = samples[(len(samples) * 95 + 99) // 100 - 1]
        for name in ['find_next_sync_huge_ms', 'find_huge_resident_before_mb', 'find_huge_resident_after_mb']:
            if find.get(name) is None:
                raise RuntimeError('missing huge-file reading: ' + name)
            values[name] = find[name]
        scope = find.get('scope_match')
        if not isinstance(scope, dict):
            raise RuntimeError('missing scope match record')
        if scope.get('complete') is not True:
            raise RuntimeError('scope match requires a complete record')
        paths = scope.get('paths')
        if type(paths) is not int or paths != 100_000:
            raise RuntimeError('scope match requires exactly 100000 paths')
        compile_ms = scope.get('compile_ms')
        if not search_timing(compile_ms):
            raise RuntimeError('scope match requires a valid compile time')
        patterns = scope.get('patterns')
        if not isinstance(patterns, list) or len(patterns) != 3:
            raise RuntimeError('scope match requires three pattern readings')
        medians = []
        for pattern in patterns:
            if not isinstance(pattern, dict):
                raise RuntimeError('invalid scope match pattern reading')
            matches, expected = pattern.get('matches'), pattern.get('expected')
            if type(matches) is not int or type(expected) is not int or not 0 <= matches == expected <= paths:
                raise RuntimeError('scope match count differs from expected or is invalid')
            samples = pattern.get('samples_ms')
            if not isinstance(samples, list) or len(samples) < 5 or not all(map(search_timing, samples)):
                raise RuntimeError('scope match requires at least five valid samples per pattern')
            medians.append(median(samples))
        values.update(scope_match_100k_ms=max(medians), scope_compile_ms=compile_ms)
        for name in ['replace_all', 'replace_all_line_start']:
            reading = find.get(name)
            if reading is not None:
                if reading.get('match_count', 0) <= 0:
                    raise RuntimeError(name + ' requires a non-zero match count')
                values[name + '_ms'] = reading['apply_ms']
                values[name + '_undo_ms'] = reading['undo_ms']
                values[name + '_match_count'] = reading['match_count']
    return values


SNIPPET_ROWS = {'snippet_keystroke_p95': 10, 'snippet_accept_ms': 16, 'snippet_tab_ms': 16}


def snippet_readings(record):
    if record is None:
        return {}

    def valid(value):
        return (type(value) in (int, float) and 0 <= value <= sys.float_info.max
                and math.isfinite(value))

    snippet = record.get('snippet')
    if not isinstance(snippet, dict):
        raise RuntimeError('missing snippet record')
    if (snippet.get('session_live') is not True or snippet.get('participant_count') != 100
            or snippet.get('stop') != 1 or type(snippet.get('stop_count')) is not int
            or snippet['stop_count'] < 3 or not snippet.get('seed')):
        raise RuntimeError('snippet requires all 100 participants at the second stop')
    times, submissions = snippet.get('keystroke_ms'), snippet.get('submissions_ms')
    if (not isinstance(times, list) or not isinstance(submissions, list)
            or len(times) != 100 or len(submissions) != 100
            or not all(map(valid, times + submissions))
            or any(a >= b for a, b in zip(submissions, submissions[1:]))):
        raise RuntimeError('snippet requires 100 uniquely matched submissions')
    accept, tab = snippet.get('accept_ms'), snippet.get('tab_ms')
    if not valid(accept) or not valid(tab):
        raise RuntimeError('snippet accept and Tab require matched submissions')
    return {'snippet_keystroke_p95': sorted(times)[94], 'snippet_accept_ms': accept, 'snippet_tab_ms': tab}


def snippet_rows(values, error):
    rows = []
    for name, threshold in SNIPPET_ROWS.items():
        if error:
            rows.append(f'{name} | informational | n/a | {error}')
        elif name not in values:
            rows.append(f'{name} | informational | n/a | NOT MEASURED')
        else:
            value = values[name]
            note = 'above report threshold' if value > threshold else 'report above'
            rows.append(f'{name} | informational | {value:.3f} ms | informational; {note} {threshold} ms')
    return rows


def run_snippet_invocation(destination, identity, window, display):
    label = destination.name
    artifact = destination.parent / f'{label}.snippet.json'
    record, values, status, exit_status = None, {}, None, 0
    try:
        with window.unit('snippet invocation', label):
            record = run('perf-completion', LARGE, destination / 'perf-completion-snippet-1.log',
                         identity, display=display, window=window, snippet=True)
            values = snippet_readings(record)
    except NotRun as error:
        status, exit_status = str(error), 2
    except (RuntimeError, OSError, subprocess.SubprocessError, ValueError, KeyError) as error:
        lines = str(error).splitlines()
        reason = next((line.removeprefix('tempest-perf-failed: ') for line in lines
                       if line.startswith('tempest-perf-failed: ')), lines[0] if lines else type(error).__name__)
        status, exit_status = f'FAILED ({reason})', 1
    try:
        artifact.write_text(json.dumps({**identity, 'label': label, 'record': record,
                                        'values': values, 'status': status}, indent=2) + '\n')
    except OSError as error:
        status, exit_status = f'FAILED ({error})', 1
    return values, status, exit_status


def load_targets(path):
    return {name: (float(value), unit) for name, value, unit in
            (line.split() for line in path.read_text().splitlines())}


def compare(limits, values, snippet=None):
    rows, missed = [], False
    limits = {**limits, **{name: limit for name, limit in AGENT_CHAT_LIMITS.items() if name in values}}
    for name, (limit, unit) in limits.items():
        value = values.get(name)
        if value is None:
            if name.startswith('large_untracked_') or name == 'python_keystroke_p95' or name in AGENT_CHAT_LIMITS:
                rows.append(f'{name} | {limit:g} {unit} | n/a | NOT MEASURED')
                continue
            status = 'NOT MEASURED' if name in {
                'signature_keystroke_p95', 'usage_keystroke_p95', 'symbol_keystroke_p95',
                'structure_results_p95', 'completion_keystroke_p95', 'completion_filter_p95',
                'rust_keystroke_p95',
            } else 'pending user run' if name == 'keystroke_submitted_p95' else 'not built yet'
            rows.append(f'{name} | {limit:g} {unit} | n/a | {status}')
            continue
        met = value == limit if name == 'folder_listings_before_interactive' else value < limit if name == 'input_frame_max' else value <= limit
        missed |= not met
        precision = 0 if unit == 'frames' else 3
        rows.append(f'{name} | {limit:g} {unit} | {value:.{precision}f} {unit} | {"met" if met else "missed"}')
    if 'closed_tabs_resident_over_idle' in values:
        rows.append(f'closed_tabs_resident_over_idle | informational | {values["closed_tabs_resident_over_idle"]:.3f} MB | '
                    'informational; Mach RSS, includes clean reusable malloc pages')
    for name, threshold in [('usage_kept_keystroke_p95', None), ('signature_show_ms', 16),
                            ('usage_apply_ms', 16), ('usage_response_ms', 500),
                            ('hover_show_ms', 16), ('hover_show_large_ms', 16), ('hover_sweep_frame_max', 16),
                            ('structure_open_ms', 1000), ('workspace_symbol_results_p95', 1000),
                            *COMPLETION_INFORMATIONAL_ROWS.items(), *FOLD_INFORMATIONAL_ROWS.items(),
                            *GIT_INFORMATIONAL_ROWS.items(), *SEARCH_INFORMATIONAL_ROWS.items(),
                            *DEBUG_VARS_INFORMATIONAL_ROWS.items(), *TEST_TREE_INFORMATIONAL_ROWS.items(),
                            *REFACTOR_INFORMATIONAL_ROWS.items(),
                            *PROBLEMS_TREE_INFORMATIONAL_ROWS.items(),
                            *JSON_VALIDATE_INFORMATIONAL_ROWS.items(),
                            *DEBUG_BREAKPOINTS_INFORMATIONAL_ROWS.items(),
                            *DEBUG_CONSOLE_INFORMATIONAL_ROWS.items(),
                            *DEBUG_ATTACH_PICKER_INFORMATIONAL_ROWS.items(),
                            *STRUCTURE_NAV_INFORMATIONAL_ROWS.items(),
                            *INLAY_INFORMATIONAL_ROWS.items(),
                            *EDITOR_VIEW_INFORMATIONAL_ROWS.items(),
                            *HISTORY_INFORMATIONAL_ROWS.items(),
                            *EDIT_ASSIST_INFORMATIONAL_ROWS.items(),
                            *POWER_SAVE_INFORMATIONAL_ROWS.items(),
                            *GIT_LOG_INFORMATIONAL_ROWS.items(), *POSTFIX_INFORMATIONAL_ROWS.items(),
                            *SAFE_DELETE_INFORMATIONAL_ROWS.items(),
                            *WEB_INFORMATIONAL_ROWS.items(), *INLINE_VALUES_INFORMATIONAL_ROWS.items(),
                            *COVERAGE_INFORMATIONAL_ROWS.items(), *TODO_TREE_INFORMATIONAL_ROWS.items(),
                            *CODE_VISION_INFORMATIONAL_ROWS.items(),
                            *NAVIGATION_DROPDOWN_INFORMATIONAL_ROWS.items(),
                            *AGENT_CHAT_INFORMATIONAL_ROWS.items()]:
        if values.get(name) is not None:
            note = 'informational'
            unit = {'log_rss_delta_mb': 'MB', 'todo_tree_rss_delta_mb': 'MB',
                    'todo_tree_hit_count': 'hits', 'code_vision_lens_rows': 'rows',
                    'code_vision_requests_per_screen': 'requests/screen',
                    'power_save_on_port_scans': 'scans'}.get(name, 'ms')
            precision = 0 if unit in {'hits', 'rows', 'requests/screen', 'scans'} else 3
            if threshold is not None:
                note += f'; {"above report threshold" if values[name] > threshold else "report above"} {threshold} {unit}'
            rows.append(f'{name} | informational | {values[name]:.{precision}f} {unit} | {note}')
        elif name in {'hover_show_ms', 'hover_show_large_ms', 'hover_sweep_frame_max'} and values.get('hover_not_run_reason'):
            rows.append(f'{name} | informational | NOT RUN | {values["hover_not_run_reason"]}')
        elif name in values.get('completion_informational_statuses', {}):
            rows.append(f'{name} | informational | n/a | {values["completion_informational_statuses"][name]}')
        elif name == 'call_hierarchy_expand_ms' and name in values:
            rows.append(f'{name} | informational | n/a | NOT MEASURED (server-bound; in-memory workload)')
        elif (name in FOLD_INFORMATIONAL_ROWS or name in GIT_INFORMATIONAL_ROWS
              or name in SEARCH_INFORMATIONAL_ROWS or name in DEBUG_VARS_INFORMATIONAL_ROWS
              or name in TEST_TREE_INFORMATIONAL_ROWS or name in PROBLEMS_TREE_INFORMATIONAL_ROWS
              or name in TODO_TREE_INFORMATIONAL_ROWS
              or name in CODE_VISION_INFORMATIONAL_ROWS
              or name in NAVIGATION_DROPDOWN_INFORMATIONAL_ROWS
              or name in JSON_VALIDATE_INFORMATIONAL_ROWS
              or name in DEBUG_BREAKPOINTS_INFORMATIONAL_ROWS
              or name in DEBUG_CONSOLE_INFORMATIONAL_ROWS
              or name in AGENT_CHAT_INFORMATIONAL_ROWS
              or name in DEBUG_ATTACH_PICKER_INFORMATIONAL_ROWS
              or name in STRUCTURE_NAV_INFORMATIONAL_ROWS
              or name in INLAY_INFORMATIONAL_ROWS
              or name in EDITOR_VIEW_INFORMATIONAL_ROWS
              or name in HISTORY_INFORMATIONAL_ROWS
              or name in EDIT_ASSIST_INFORMATIONAL_ROWS
              or name in POWER_SAVE_INFORMATIONAL_ROWS
              or name in POSTFIX_INFORMATIONAL_ROWS
              or name in SAFE_DELETE_INFORMATIONAL_ROWS
              or name in WEB_INFORMATIONAL_ROWS or name in INLINE_VALUES_INFORMATIONAL_ROWS
              or name in COVERAGE_INFORMATIONAL_ROWS) and name in values:
            reason = values.get('usages_timeout') if name in {'usages_response_ms', 'usages_tree_ms'} else None
            status = f'NOT MEASURED ({reason})' if reason else 'NOT MEASURED'
            rows.append(f'{name} | informational | n/a | {status}')
        elif name in REFACTOR_INFORMATIONAL_ROWS and name in values:
            rows.append(f'{name} | informational | n/a | NOT MEASURED')
    for name in FRAMEWORKS_INFORMATIONAL_ROWS:
        if name in values:
            if values[name] is None:
                rows.append(f'{name} | informational | n/a | NOT MEASURED')
            else:
                rows.append(f'{name} | informational | {values[name]:.3f} ms | informational')
    for name, threshold in RUST_INFORMATIONAL_ROWS.items():
        if name not in values:
            continue
        limit = 'informational' if threshold is None else f'{threshold:g} ms (report only)'
        value = values[name]
        if value is None:
            rows.append(f'{name} | {limit} | n/a | NOT MEASURED')
            continue
        verdict = 'informational'
        if threshold is not None:
            verdict = 'above report threshold' if value > threshold else 'within report threshold'
        rows.append(f'{name} | {limit} | {value:.3f} ms | {verdict}')
    if 'rust_keystroke_p95' in values:
        rows.append('rust_physical_key_p95 | 10 ms (report only) | n/a | pending user run')
    for name in ['occurrence_caret_keystroke_p95', 'capped_caret_keystroke_p95']:
        if name in values:
            note = 'informational; investigate above 50 ms' if name == 'capped_caret_keystroke_p95' and values[name] > 50 else 'informational'
            rows.append(f'{name} | informational | {values[name]:.3f} ms | {note}')
    for name, threshold, unit in [
            ('scope_compile_ms', None, 'ms'),
            ('find_open_editor_keystroke_p95', 10, 'ms'),
            ('find_results_huge_p95', 500, 'ms'),
            ('find_next_sync_huge_ms', 250, 'ms'),
            ('find_huge_resident_before_mb', None, 'MB'),
            ('find_huge_resident_after_mb', None, 'MB')]:
        if name in values:
            note = 'informational'
            if threshold is not None:
                note += f'; {"above report threshold" if values[name] > threshold else "report above"} {threshold} {unit}'
            rows.append(f'{name} | informational | {values[name]:.3f} {unit} | {note}')
    for name in ['replace_all', 'replace_all_line_start']:
        if name + '_ms' in values:
            note = 'informational; above report threshold 250 ms' if values[name + '_ms'] > 250 else 'informational; report above 250 ms'
            rows.append(f'{name}_ms | informational | {values[name + "_ms"]:.3f} ms | {note}')
            rows.append(f'{name}_undo_ms | informational | {values[name + "_undo_ms"]:.3f} ms | informational')
            rows.append(f'{name}_match_count | informational | {values[name + "_match_count"]:g} matches | informational')
    if snippet is not None:
        rows.extend(snippet_rows(*snippet))
    return rows, missed


SCENARIOS = ('perf-open', 'perf-tree', 'perf-file', 'perf-memory', 'perf-busy',
             'perf-palette', 'perf-carets', 'perf-find', 'perf-lsp', 'perf-completion')


def arguments():
    parser = argparse.ArgumentParser(prog='scripts/perf.sh')
    parser.add_argument('label')
    parser.add_argument('scenarios', nargs='*', metavar='scenario')
    parser.add_argument('--window')
    parser.add_argument('--budget-min', type=float)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--diagnostic', action='store_true')
    mode.add_argument('--guard-smoke', action='store_true')
    mode.add_argument('--snippet-only', action='store_true')
    parser.add_argument('--file')
    parser.add_argument('--memory-kind', choices=['large', 'sample', 'tree-control'])
    parser.add_argument('--pause', choices=['source-tabs', 'closed-tabs', 'closed-tabs-control', 'before-scroll'],
                        action='append', default=[])
    parser.add_argument('--inspect', action='store_true')
    parser.add_argument('--trace-seconds', type=int, choices=range(1, 31), metavar='1..30')
    parser.add_argument('--profile', action='store_true')
    options = parser.parse_intermixed_args()
    for label in (options.label, options.window or options.label):
        if not re.fullmatch(r'[A-Za-z0-9_.-]+', label) or label in {'.', '..'}:
            parser.error('invalid label or window name')
    if not set(options.scenarios) <= {*SCENARIOS, 'perf-fold', 'perf-git', 'perf-find-tree',
                                      'perf-replace-preview', 'perf-usages', 'perf-search-everywhere',
                                      'perf-debug-vars', 'perf-test-tree', 'perf-refactor', 'perf-problems-tree',
                                      'perf-json-validate',
                                      'perf-debug-breakpoints', 'perf-debug-console',
                                      'perf-debug-attach-picker', 'perf-structure-nav', 'perf-inlay',
                                      'perf-editor-view', 'perf-history', 'perf-edit-assist',
                                      'perf-large-untracked', 'perf-power-save', 'perf-git-log',
                                      'perf-postfix', 'perf-safe-delete', 'perf-web', *TEST_DEBUG_SCENARIOS,
                                      'perf-todo-tree', 'perf-code-vision', 'perf-navigation-dropdown',
                                      'perf-python-typing',
                                      'perf-frameworks',
                                      'perf-rust', 'perf-agent-chat'}:
        parser.error('invalid scenario')
    if bool(options.window) != (options.budget_min is not None):
        parser.error('--window and --budget-min must be supplied together')
    if options.budget_min is not None and not (0 < options.budget_min <= 90):
        parser.error('--budget-min must be greater than zero and at most 90')
    if options.diagnostic:
        if re.fullmatch(r'final-.*|pr.*-[abc]|prp-[abc].*', options.label):
            parser.error('diagnostic labels cannot be formal labels')
        if len(options.scenarios) != 1:
            parser.error('diagnostic mode requires one scenario')
        scenario = options.scenarios[0]
        if options.file and (scenario != 'perf-file' or Path(options.file).is_absolute()
                             or '..' in Path(options.file).parts):
            parser.error('--file requires a relative perf-file path')
        if options.memory_kind and scenario != 'perf-memory':
            parser.error('--memory-kind requires perf-memory')
        if len(set(options.pause)) != len(options.pause):
            parser.error('duplicate pause point')
        points = {
            ('perf-memory', 'large'): {'source-tabs', 'closed-tabs'},
            ('perf-memory', 'tree-control'): {'closed-tabs-control'},
            ('perf-tree', 'large'): {'before-scroll'},
            ('perf-file', 'large'): {'before-scroll'},
            ('perf-busy', 'large'): {'before-scroll'},
        }
        if not set(options.pause) <= points.get((scenario, options.memory_kind or 'large'), set()):
            parser.error('pause point is unavailable for this workload')
        if options.inspect and (scenario != 'perf-memory' or not options.pause):
            parser.error('--inspect requires a memory pause')
        if options.trace_seconds and 'before-scroll' not in options.pause:
            parser.error('--trace-seconds requires --pause before-scroll')
    elif options.file or options.memory_kind or options.pause or options.inspect or options.trace_seconds or options.profile:
        parser.error('file, memory, pause, tools and profile require --diagnostic')
    if options.guard_smoke and options.scenarios != ['perf-tree']:
        parser.error('--guard-smoke requires perf-tree')
    if options.snippet_only and options.scenarios != ['perf-completion']:
        parser.error('--snippet-only requires perf-completion')
    return options


def ensure_monitor():
    helper = ROOT / 'target/perf-window-state'
    source = ROOT / 'scripts/perf-window-state.swift'
    if not helper.exists() or helper.stat().st_mtime < source.stat().st_mtime:
        try:
            subprocess.run(['/usr/bin/swiftc', str(source), '-o', str(helper)], check=True)
        except (OSError, subprocess.SubprocessError) as error:
            raise NotRun('monitor', str(error)) from error
    return helper


def main():
    options = arguments()
    label = options.label
    scenarios = options.scenarios or SCENARIOS
    destination = ROOT / 'target/perf' / label
    destination.mkdir(parents=True)
    table_path = destination.parent / f'{label}.txt'
    try:
        inherited_names()
        with frozen_binary('TEMPEST_PERF_BINARY') as identity, \
                Window(options.window or label, options.budget_min or 60) as window:
            helper = ensure_monitor()
            smoke = helper.with_name('perf-window-state-smoke.json')
            monitor_hash = binary_digest(helper)
            if options.diagnostic and (not smoke.is_file() or
                                       json.loads(smoke.read_text())['monitor_sha256'] != monitor_hash):
                raise NotRun('monitor', 'the window monitor has no passing native smoke')
            if options.snippet_only:
                result = run_set(destination, scenarios, identity, window, options)
            else:
                with window.unit('diagnostic' if options.diagnostic else 'scenario set', label):
                    result = run_set(destination, scenarios, identity, window, options)
        if options.snippet_only:
            values, status, exit_status = result
            print(status or json.dumps(values), file=sys.stderr if status else sys.stdout)
            return exit_status
        if options.diagnostic:
            diagnostic_path = destination.parent / f'{label}.diagnostic.json'
            diagnostic_path.write_text(json.dumps(result, indent=2) + '\n')
            return 0
        table, missed = result
        table_path.write_text(table)
        if options.guard_smoke:
            smoke.write_text(json.dumps({**identity, 'label': label, 'monitor_sha256': monitor_hash}) + '\n')
    except (RuntimeError, subprocess.SubprocessError, OSError, KeyError, ValueError) as error:
        (destination.parent / f'{label}.failed.txt').write_text(f'no table: {error}\n')
        if options.diagnostic:
            (destination.parent / f'{label}.diagnostic.json').write_text(
                json.dumps({'label': label, 'status': str(error)}, indent=2) + '\n')
        raise
    print(table, end='')
    return int(missed)


def run_diagnostic(destination, fixture, identity, window, options, display):
    scenario, = options.scenarios
    file = (options.file or 'src/compiler/checker.ts') if scenario == 'perf-file' else None
    memory = (options.memory_kind or 'large') if scenario == 'perf-memory' else None
    path = fixture if memory == 'sample' or (file and file.startswith('perf/')) else LARGE
    if scenario == 'perf-edit-assist':
        path = fixture / 'stress'
    if scenario == 'perf-large-untracked':
        path = LARGE_UNTRACKED
    if scenario == 'perf-git-log':
        path = LARGE_LOG
    if scenario in {'perf-todo-tree', 'perf-code-vision', 'perf-navigation-dropdown'}:
        path = None  # run() creates an empty project per attempt.
    if scenario == 'perf-rust':
        path = ROOT / 'fixtures/rust-sample'
    record = run_pair(lambda log, fresh: run(scenario, path, log, identity, file, memory,
                                             display=display, window=window, fresh_since=fresh, diagnostic=options),
                      destination, scenario, window)
    return {**identity, 'scenario': scenario, 'file': file, 'memory_kind': memory,
            'record': record}


def run_set(destination, scenarios, identity, window, options):
    snapshot = command('/usr/sbin/system_profiler', 'SPDisplaysDataType', '-json')
    (destination / 'displays.txt').write_text(snapshot + '\n')
    display = main_display(snapshot)
    if 'perf-fold' in scenarios:
        require_fold_display(display)
    if 'perf-git' in scenarios and display['hz'] is None:
        raise NotRun('display', 'perf-git requires a main display with a known refresh rate')
    if 'perf-find-tree' in scenarios and display['hz'] is None:
        raise NotRun('display', 'perf-find-tree requires a main display with a known refresh rate')
    if 'perf-replace-preview' in scenarios and display['hz'] is None:
        raise NotRun('display', 'perf-replace-preview requires a main display with a known refresh rate')
    if 'perf-usages' in scenarios and display['hz'] is None:
        raise NotRun('display', 'perf-usages requires a main display with a known refresh rate')
    if 'perf-search-everywhere' in scenarios and display['hz'] is None:
        raise NotRun('display', 'perf-search-everywhere requires a main display with a known refresh rate')
    if 'perf-git-log' in scenarios and display['hz'] is None:
        raise NotRun('display', 'perf-git-log requires a main display with a known refresh rate')
    if display['hz'] is None:
        raise RuntimeError('main display refresh rate is unavailable')
    needs_typescript = options.snippet_only or any(
        scenario not in {'perf-large-untracked', 'perf-git-log', 'perf-web', *TEST_DEBUG_SCENARIOS,
                         'perf-todo-tree', 'perf-code-vision', 'perf-navigation-dropdown',
                         'perf-python-typing',
                         'perf-frameworks',
                         'perf-rust', 'perf-agent-chat'}
        for scenario in scenarios)
    if needs_typescript:
        if not LARGE.is_dir():
            raise NotRun('fixture', f'large fixture is missing: {LARGE}')
        if command('git', '-C', str(LARGE), 'rev-parse', 'HEAD') != PIN:
            raise RuntimeError('large fixture commit mismatch')
        if command('git', '-C', str(LARGE), 'status', '--porcelain'):
            raise RuntimeError('large fixture is modified')
    if 'perf-large-untracked' in scenarios:
        if not (LARGE_UNTRACKED / '.git').is_dir() or not (LARGE_UNTRACKED / 'plans/README.md').is_file():
            raise NotRun('fixture', 'run sh scripts/prepare-large-untracked.sh')
        verify_large_untracked_manifest(LARGE_UNTRACKED)
    if 'perf-git-log' in scenarios:
        verify_large_log(LARGE_LOG)
    web_source = ROOT / 'fixtures' / 'web-sample'
    if 'perf-web' in scenarios and not (web_source / 'perf/large.css').is_file():
        raise NotRun('fixture', 'Run fixtures/web-sample/prepare.sh first')
    rust_source = ROOT / 'fixtures' / 'rust-sample'
    if 'perf-rust' in scenarios and not (rust_source / 'perf/large.rs').is_file():
        raise NotRun('fixture', 'Run fixtures/rust-sample/prepare.sh first')
    if options.snippet_only:
        result = run_snippet_invocation(destination, identity, window, display)
        if command('git', '-C', str(LARGE), 'status', '--porcelain'):
            raise RuntimeError('large fixture changed during scenario')
        return result
    large = sample = tree = busy = palette = carets = find = lsp = completion = fold = git = search = None
    frameworks = None
    python_typing = None
    rust = None
    replace_preview = usages = everywhere = None
    debug_vars = test_tree = problems_tree = None
    todo_tree = code_vision = navigation_dropdown = None
    refactor = None
    json_validate = debug_breakpoints = None
    debug_console = debug_attach_picker = None
    agent_chat = None
    structure_nav = None
    inlay = None
    editor_view = None
    history = None
    edit_assist = None
    large_untracked = None
    power_save = None
    git_log = None
    postfix = None
    safe_delete = None
    web = None
    test_debug_records = {}
    files = []
    memory = {}
    with tempfile.TemporaryDirectory(prefix='Dự án thử ', dir='/tmp') as copy:
        fixture = Path(copy, 'ts-sample')
        if needs_typescript:
            shutil.copytree(ROOT / 'fixtures/ts-sample', fixture, symlinks=True)
        if 'perf-web' in scenarios:
            web_fixture = shutil.copytree(web_source, Path(copy, 'web-sample'),
                                          symlinks=True, ignore=shutil.ignore_patterns('node_modules'))
            for copy_number in range(1, 4):
                shutil.copyfile(web_fixture / 'perf/large.css',
                                web_fixture / f'perf/copy-{copy_number}.css')
        if set(scenarios).intersection(TEST_DEBUG_SCENARIOS):
            test_debug_fixture = Path(copy, 'test-debug')
            test_debug_fixture.mkdir()
            (test_debug_fixture / 'README.md').write_text('# Test and debug workload\n')
        if options.diagnostic:
            diagnostic = run_diagnostic(destination, fixture, identity, window, options, display)
            if needs_typescript and command('git', '-C', str(LARGE), 'status', '--porcelain'):
                raise RuntimeError('large fixture changed during scenario')
            return diagnostic
        for scenario in scenarios:
            if scenario == 'perf-file':
                for name, path, file in [('checker', LARGE, 'src/compiler/checker.ts'),
                                         ('typescript', fixture, 'perf/typescript.js'),
                                         ('minified', fixture, 'perf/min.js'),
                                         ('huge', fixture, 'perf/huge.js')]:
                    result = run_pair(lambda log, fresh: run(scenario, path, log, identity, file,
                                                               display=display, window=window,
                                                               fresh_since=fresh),
                                      destination, f'{scenario}-{name}', window)
                    files.append((name, result))
                continue
            projects = [('large', LARGE)] if scenario != 'perf-structure-nav' else []
            if scenario == 'perf-large-untracked':
                projects = [('untracked', LARGE_UNTRACKED)]
            if scenario == 'perf-git-log':
                projects = [('large-log', LARGE_LOG)]
            if scenario == 'perf-todo-tree':
                projects = [('todo', None)]
            if scenario == 'perf-code-vision':
                projects = [('vision', None)]
            if scenario == 'perf-navigation-dropdown':
                projects = [('navigation', None)]
            if scenario in ['perf-open', 'perf-memory', 'perf-structure-nav']:
                projects.append(('sample', fixture))
            if scenario == 'perf-edit-assist':
                projects = [('stress', fixture / 'stress')]
            if scenario == 'perf-safe-delete':
                projects = [('sample', fixture)]
            if scenario == 'perf-web':
                projects = [('css', web_fixture)]
            if scenario in TEST_DEBUG_SCENARIOS:
                projects = [('in-memory', test_debug_fixture)]
            if scenario == 'perf-frameworks':
                projects = [('sfc', None)]
            if scenario == 'perf-python-typing':
                projects = [('python', None)]
            if scenario == 'perf-rust':
                projects = [('typing-structure', rust_source)]
            if scenario == 'perf-agent-chat':
                projects = [('in-memory', None)]
            for kind, path in projects:
                result = run_pair(lambda log, fresh: run(scenario, path, log, identity,
                                                         memory=kind if scenario == 'perf-memory' else None,
                                                         display=display, window=window, fresh_since=fresh),
                                  destination, f'{scenario}-{kind}', window, retry_allowed=not options.guard_smoke)
                if scenario == 'perf-open':
                    if kind == 'large': large = result
                    else: sample = result
                elif scenario == 'perf-memory': memory[kind] = result
                elif scenario == 'perf-busy': busy = result
                elif scenario == 'perf-palette': palette = result
                elif scenario == 'perf-carets': carets = result
                elif scenario == 'perf-find': find = result
                elif scenario == 'perf-lsp': lsp = result
                elif scenario == 'perf-completion': completion = result
                elif scenario == 'perf-fold': fold = result
                elif scenario == 'perf-git': git = result
                elif scenario == 'perf-find-tree': search = result
                elif scenario == 'perf-replace-preview': replace_preview = result
                elif scenario == 'perf-usages': usages = result
                elif scenario == 'perf-search-everywhere': everywhere = result
                elif scenario == 'perf-debug-vars': debug_vars = result
                elif scenario == 'perf-test-tree': test_tree = result
                elif scenario == 'perf-refactor': refactor = result
                elif scenario == 'perf-problems-tree': problems_tree = result
                elif scenario == 'perf-todo-tree': todo_tree = result
                elif scenario == 'perf-code-vision': code_vision = result
                elif scenario == 'perf-navigation-dropdown': navigation_dropdown = result
                elif scenario == 'perf-json-validate': json_validate = result
                elif scenario == 'perf-debug-breakpoints': debug_breakpoints = result
                elif scenario == 'perf-debug-console': debug_console = result
                elif scenario == 'perf-debug-attach-picker': debug_attach_picker = result
                elif scenario == 'perf-structure-nav': structure_nav = result
                elif scenario == 'perf-inlay': inlay = result
                elif scenario == 'perf-editor-view': editor_view = result
                elif scenario == 'perf-history': history = result
                elif scenario == 'perf-edit-assist': edit_assist = result
                elif scenario == 'perf-large-untracked': large_untracked = result
                elif scenario == 'perf-power-save': power_save = result
                elif scenario == 'perf-git-log': git_log = result
                elif scenario == 'perf-postfix': postfix = result
                elif scenario == 'perf-safe-delete': safe_delete = result
                elif scenario == 'perf-web': web = result
                elif scenario in TEST_DEBUG_SCENARIOS: test_debug_records[scenario] = result
                elif scenario == 'perf-frameworks': frameworks = result
                elif scenario == 'perf-python-typing': python_typing = result
                elif scenario == 'perf-rust': rust = result
                elif scenario == 'perf-agent-chat': agent_chat = result
                else: tree = result
    if needs_typescript and command('git', '-C', str(LARGE), 'status', '--porcelain'):
        raise RuntimeError('large fixture changed during scenario')
    limits = load_targets(ROOT / 'scripts/perf-targets.txt')
    values = readings(large, sample, tree, files, (memory['large'], memory['sample']) if memory else (),
                      busy, palette=palette, carets=carets, find=find, lsp=lsp, completion=completion)
    values.update(fold_readings(fold))
    values.update(git_readings(git))
    values.update(search_readings(search))
    values.update(replace_preview_readings(replace_preview))
    values.update(usages_readings(usages))
    values.update(search_everywhere_readings(everywhere))
    values.update(debug_vars_readings(debug_vars))
    values.update(test_tree_readings(test_tree))
    values.update(refactor_readings(refactor))
    values.update(problems_tree_readings(problems_tree))
    values.update(json_validate_readings(json_validate))
    values.update(debug_breakpoints_readings(debug_breakpoints))
    values.update(debug_console_readings(debug_console))
    values.update(debug_attach_picker_readings(debug_attach_picker))
    values.update(structure_nav_readings(structure_nav))
    values.update(inlay_readings(inlay))
    values.update(editor_view_readings(editor_view))
    values.update(history_readings(history))
    values.update(edit_assist_readings(edit_assist))
    if large_untracked is not None:
        values.update(large_untracked_readings(large_untracked))
    if git_log is not None:
        values.update(git_log_readings(git_log))
    values.update(power_save_readings(power_save))
    values.update(postfix_readings(postfix))
    values.update(safe_delete_readings(safe_delete))
    values.update(web_readings(web))
    values.update(inline_values_readings(test_debug_records.get('perf-inline-values')))
    values.update(coverage_readings(test_debug_records.get('perf-coverage')))
    values.update(todo_tree_readings(todo_tree))
    values.update(code_vision_readings(code_vision))
    values.update(navigation_dropdown_readings(navigation_dropdown))
    values.update(frameworks_readings(frameworks))
    values.update(python_typing_readings(python_typing))
    values.update(rust_readings(rust))
    values.update(agent_chat_readings(agent_chat))
    snippet = None
    if completion is not None:
        snippet_values, status, _ = run_snippet_invocation(destination, identity, window, display)
        snippet = snippet_values, status
    rows, missed = compare(limits, values, snippet)
    return table_header(display['name'], display['hz'], identity) + '\n'.join(rows) + '\n', missed


def table_header(display, hz, identity):
    return (f'{display} main {hz:g} Hz; warm second run; '
            f'binary={identity["binary"]}; sha256={identity["sha256"]}\n'
            'name | limit | measured | verdict\n')


def problems_tree_readings(record):
    if record is None:
        return dict.fromkeys(PROBLEMS_TREE_INFORMATIONAL_ROWS)
    tree = record.get('problems_tree') if isinstance(record, dict) else None
    if not isinstance(tree, dict) or tree.get('complete') is not True:
        raise RuntimeError('perf-problems-tree requires a completed workload record')
    for field, count in [('file_count', 200), ('problem_count', 10_000)]:
        actual = tree.get(field)
        if type(actual) is not int or actual != count:
            raise RuntimeError(f'perf-problems-tree requires {field} to be {count}')
    scroll = tree.get('scroll_ms')
    if not isinstance(scroll, list) or len(scroll) < 300:
        raise RuntimeError('perf-problems-tree requires at least 300 submitted pages')
    update = tree.get('update_ms')
    if not all(type(value) in (int, float) and 0 <= value <= sys.float_info.max
               and math.isfinite(value) for value in [*scroll, update]):
        raise RuntimeError('perf-problems-tree has invalid timings')
    return {'problems_tree_scroll_frame_p95': sorted(scroll)[(len(scroll) * 95 + 99) // 100 - 1],
            'problems_tree_update_ms': update}


def todo_tree_readings(record):
    if record is None:
        return TODO_TREE_INFORMATIONAL_ROWS.copy()
    tree = record.get('todo_tree') if isinstance(record, dict) else None
    if not isinstance(tree, dict) or tree.get('complete') is not True:
        raise RuntimeError('perf-todo-tree requires a completed workload record')
    hits, frames = tree.get('hit_count'), tree.get('scroll_frames')
    if type(hits) is not int or hits != 20_000:
        raise RuntimeError('perf-todo-tree requires exactly 20000 hits')
    if type(frames) is not int or frames < 300:
        raise RuntimeError('perf-todo-tree requires at least 300 submitted pages')
    for name in ('first_scan_ms', 'open_to_frame_ms', 'scroll_frame_p95', 'rss_delta_mb'):
        value = tree.get(name)
        minimum = -sys.float_info.max if name == 'rss_delta_mb' else 0
        if type(value) not in (int, float) or not minimum <= value <= sys.float_info.max:
            raise RuntimeError(f'perf-todo-tree has invalid {name}')
    if tree['open_to_frame_ms'] < tree['first_scan_ms']:
        raise RuntimeError('perf-todo-tree submitted the tree before the scan finished')
    return {row: tree[row.removeprefix('todo_tree_')] for row in TODO_TREE_INFORMATIONAL_ROWS}


def navigation_dropdown_readings(record):
    if record is None:
        return NAVIGATION_DROPDOWN_INFORMATIONAL_ROWS.copy()
    dropdown = record.get('navigation_dropdown') if isinstance(record, dict) else None
    elapsed = dropdown.get('open_to_frame_ms') if isinstance(dropdown, dict) else None
    if type(elapsed) not in (int, float) or not 0 <= elapsed <= sys.float_info.max:
        raise RuntimeError('perf-navigation-dropdown requires a valid submitted-frame time')
    return {'navigation_dropdown_open_to_frame_ms': elapsed}


def code_vision_readings(record):
    if record is None:
        return CODE_VISION_INFORMATIONAL_ROWS.copy()
    vision = record.get('code_vision') if isinstance(record, dict) else None
    if not isinstance(vision, dict) or vision.get('complete') is not True:
        raise RuntimeError('perf-code-vision requires a completed workload record')
    rows, requests = vision.get('lens_rows'), vision.get('requests_per_screen')
    if type(rows) is not int or rows != 800:
        raise RuntimeError('perf-code-vision requires exactly 800 lens rows')
    if type(requests) is not int or not 0 < requests <= rows:
        raise RuntimeError('perf-code-vision has invalid requests_per_screen')
    for name in ('scroll_frames', 'scroll_frames_off'):
        frames = vision.get(name)
        if type(frames) is not int or frames != 300:
            raise RuntimeError(f'perf-code-vision requires 300 submitted frames for {name}')
    for name in ('scroll_frame_p95', 'scroll_frame_p95_off'):
        value = vision.get(name)
        if type(value) not in (int, float) or not 0 <= value <= sys.float_info.max:
            raise RuntimeError(f'perf-code-vision has invalid {name}')
    return {row: vision[row.removeprefix('code_vision_')] for row in CODE_VISION_INFORMATIONAL_ROWS}


def verify_large_log(root):
    if not (root / '.git').is_dir() or not (root / 'README.md').is_file():
        raise NotRun('fixture', 'run sh scripts/prepare-large-log.sh')
    if any((root / '.git/objects/info').glob('commit-graph*')):
        raise NotRun('fixture', 'large-log contains a commit graph')
    if command('git', '-C', str(root), 'rev-parse', 'HEAD') != LARGE_LOG_PIN:
        raise NotRun('fixture', 'large-log HEAD does not match the pin')
    if command('git', '-C', str(root), 'rev-list', '--count', '--all') != str(LARGE_LOG_ROWS):
        raise NotRun('fixture', 'large-log requires exactly 100000 commits')
    if command('git', '-C', str(root), 'status', '--porcelain'):
        raise NotRun('fixture', 'large-log worktree is modified')


def large_untracked_manifest(root):
    def fail_walk(error):
        raise error

    entries = []
    for directory, dirs, files in os.walk(root, onerror=fail_walk):
        if Path(directory) == root and '.git' in dirs:
            dirs.remove('.git')
        for name in dirs:
            if (Path(directory) / name).is_symlink():
                raise ValueError('fixture contains a symlinked directory')
        for name in files:
            path = Path(directory) / name
            metadata = path.lstat()
            if not stat.S_ISREG(metadata.st_mode):
                raise ValueError('fixture contains a non-regular file')
            entries.append((os.fsencode(path.relative_to(root)), metadata.st_size))

    digest = hashlib.sha256()
    for path, size in sorted(entries):
        digest.update(path + b'\0' + str(size).encode('ascii') + b'\0')
    return digest.hexdigest()


def verify_large_untracked_manifest(root):
    try:
        expected = (root / LARGE_UNTRACKED_MANIFEST).read_text().strip()
        if large_untracked_manifest(root) == expected:
            return
    except (OSError, ValueError) as error:
        raise NotRun('fixture', f'cannot verify the large untracked manifest ({error})') from error
    raise NotRun('fixture', 'large untracked manifest mismatch; move the fixture aside and regenerate it')


def large_untracked_readings(record):
    workload = record.get('large_untracked')
    count = workload.get('untracked_count') if isinstance(workload, dict) else None
    if type(count) is not int or count != LARGE_UNTRACKED_FILE_COUNT:
        raise RuntimeError('perf-large-untracked requires an adopted status with '
                           f'{LARGE_UNTRACKED_FILE_COUNT:,} untracked entries')
    interactive = record.get('interactive')
    peak = workload.get('peak_footprint_mb')
    if not all(search_timing(value) and value > 0 for value in (interactive, peak)):
        raise RuntimeError('perf-large-untracked requires interactive timing and peak physical footprint')
    resident = record.get('peak_resident_mb')
    if not search_timing(resident) or resident <= 0:
        raise RuntimeError('perf-large-untracked requires peak resident memory')
    edits = workload.get('typing_edits')
    if (not isinstance(edits, list) or len(edits) != 100
            or not all(isinstance(edit, list) and len(edit) == 3
                       and all(map(search_timing, edit)) and interactive <= edit[0] <= edit[1] < edit[2]
                       for edit in edits)
            or any(left[2] > right[0] for left, right in zip(edits, edits[1:]))):
        raise RuntimeError('perf-large-untracked requires 100 distinct presented typing edits')
    scans = []
    for span in record.get('work_profiles', []):
        if span.get('scope') == 'git.status':
            start, duration = span.get('start'), span.get('wall_ms')
            if not all(map(search_timing, (start, duration))) or duration == 0:
                raise RuntimeError('perf-large-untracked has an invalid Git status interval')
            scans.append((start, start + duration))
    def overlaps_scan(start, end):
        return any(start < scan_end and scan_start < end for scan_start, scan_end in scans)

    latencies = [end - dispatch for dispatch, _, end in edits if overlaps_scan(dispatch, end)]
    if len(latencies) < 10:
        raise RuntimeError('perf-large-untracked requires at least 10 typing edits overlapping a Git status scan')
    frames = sorted(end - draw for _, draw, end in edits if overlaps_scan(draw, end))
    if not frames:
        raise RuntimeError('perf-large-untracked requires submitted typing frames overlapping a Git status scan')
    return {
        'large_untracked_interactive': interactive,
        'large_untracked_peak_footprint': peak,
        'large_untracked_typing_frame_p95': frames[(len(frames) * 95 + 99) // 100 - 1],
        'large_untracked_typing_frame_max': frames[-1],
        'large_untracked_typing_latency_max': max(latencies),
        'large_untracked_peak_resident': resident,
    }


TEST_DEBUG_SCENARIOS = ('perf-inline-values', 'perf-coverage')
INLINE_VALUES_INFORMATIONAL_ROWS = {
    'inline_values_step_p95': 16,
    'inline_values_scroll_frame_p95': 10,
}
COVERAGE_INFORMATIONAL_ROWS = {
    'coverage_tree_scroll_frame_p95': 10,
    'coverage_apply_p95': 16,
    'coverage_gutter_scroll_frame_p95': 10,
}


def inline_values_readings(record):
    return test_debug_readings(
        record, 'perf-inline-values', 'inline_values', {'variable_count': 200},
        INLINE_VALUES_INFORMATIONAL_ROWS, [('step_ms', 100), ('scroll_ms', 300)],
    )


def coverage_readings(record):
    return test_debug_readings(
        record, 'perf-coverage', 'coverage', {'file_count': 20_000, 'folder_count': 1_000},
        COVERAGE_INFORMATIONAL_ROWS,
        [('tree_scroll_ms', 300), ('apply_ms', 20), ('gutter_scroll_ms', 300)],
    )


def test_debug_readings(record, scenario, section, counts, rows, samples):
    if record is None:
        return dict.fromkeys(rows)
    workload = record.get(section) if isinstance(record, dict) else None
    if not isinstance(workload, dict) or workload.get('complete') is not True:
        raise RuntimeError(f'{scenario} requires a completed workload record')
    for name, minimum in counts.items():
        count = workload.get(name)
        if type(count) is not int or count < minimum:
            raise RuntimeError(f'{scenario} requires {name} of at least {minimum}')
    values = {}
    for name, (field, minimum) in zip(rows, samples, strict=True):
        timings = workload.get(field)
        if not isinstance(timings, list) or len(timings) < minimum:
            raise RuntimeError(f'{name} requires at least {minimum} valid samples')
        if not all(type(value) in (int, float) and 0 <= value <= sys.float_info.max
                   and math.isfinite(value) for value in timings):
            raise RuntimeError(f'{name} has invalid timings')
        values[name] = sorted(timings)[(len(timings) * 95 + 99) // 100 - 1]
    return values


if __name__ == '__main__':
    try:
        sys.exit(main())
    except NotRun as error:
        print(error, file=sys.stderr)
        sys.exit(2)
    except (RuntimeError, subprocess.SubprocessError, OSError, KeyError, ValueError) as error:
        raise SystemExit(str(error))
