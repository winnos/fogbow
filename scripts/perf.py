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
from contextlib import contextmanager

ROOT = Path(__file__).resolve().parent.parent
PIN = 'c63de15a992d37f0d6cec03ac7631872838602cb'
LARGE = ROOT / 'fixtures/large/TypeScript'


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


def main_display(text):
    blocks = re.split(r'(?m)^        ([^\n]+):\n', text)
    for i in range(1,len(blocks),2):
        body=blocks[i+1]
        if 'Main Display: Yes' in body:
            rate=re.search(r'@\s*([0-9.]+)Hz',body)
            if not rate or float(rate[1]) <= 0: raise RuntimeError('main display refresh rate is unavailable')
            return blocks[i].strip(),float(rate[1])
    raise RuntimeError('main display is unavailable')


def machine_snapshot(pid=None):
    # ucomm is the kernel accounting name; comm can contain rewritten argv.
    result = {'at_ns': time.time_ns(),
            'load': command('/usr/sbin/sysctl', '-n', 'vm.loadavg'),
            'processes': command('/bin/ps', '-axo', 'pid,ppid,pcpu,ucomm')}
    if pid:
        result['window'] = json.loads(command(str(ROOT/'target/perf-window-state'),str(pid)))
    return result


def run(scenario, fixture, log, identity, file=None, memory=None, refresh_ms=None):
    with tempfile.TemporaryDirectory(prefix='tempest-perf-runtime-') as runtime:
        Path(runtime, 'trust.json').write_text('[]\n')
        settings = {'TEMPEST_SCENE': scenario, 'TEMPEST_MEASURE': '1',
               'TEMPEST_APPEARANCE': 'dark', 'TMPDIR': runtime,
               'PATH': str(ROOT/'fixtures/ts-sample/node_modules/.bin') + os.pathsep + os.environ.get('PATH',''),
               'TEMPEST_LSP_LOG': str(log.with_suffix('.lsp.jsonl'))}
        if file:
            settings['TEMPEST_PERF_FILE'] = file
        if memory:
            settings['TEMPEST_PERF_MEMORY_KIND'] = memory
        context = {**identity, 'attempt': log.stem,
                   'inherited_names': inherited_names(), 'settings': settings,
                   'thermal_before': command('/usr/bin/pmset', '-g', 'therm'),
                   'top_before': command('/usr/bin/top', '-l', '1', '-n', '15', '-o', 'cpu',
                                         '-stats', 'pid,cpu,time,threads,state'),
                   'samples': [machine_snapshot()]}
        finished = threading.Event()
        def monitor():
            try:
                while not finished.is_set():
                    context['samples'].append(machine_snapshot(context.get('pid')))
                    finished.wait(2)
            except (OSError, subprocess.SubprocessError) as error:
                context['monitor_error'] = str(error)
        settings['TEMPEST_PROCESS_START_NS'] = str(time.time_ns())
        context['process_start_ns'] = int(settings['TEMPEST_PROCESS_START_NS'])
        out_path, err_path = log.with_suffix('.stdout'), log.with_suffix('.stderr')
        with out_path.open('xb') as out, err_path.open('xb') as err:
            process = subprocess.Popen([identity['binary'], str(fixture)],
                                       env={**os.environ, **settings}, stdout=out, stderr=err)
            context['pid'] = process.pid
            observer = threading.Thread(target=monitor)
            observer.start()
            try:
                process.wait(timeout=180 if scenario == 'perf-completion' else 45)
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait()
                finished.set()
                observer.join()
                stderr = err_path.read_text(errors='replace')
                log.write_text(out_path.read_text(errors='replace') + stderr)
                context['samples'].append(machine_snapshot(context.get('pid')))
                context['thermal_after'] = command('/usr/bin/pmset', '-g', 'therm')
                log.with_suffix('.machine.json').write_text(json.dumps(context, indent=2) + '\n')
        if 'monitor_error' in context:
            raise RuntimeError(f'machine load monitoring failed: {context["monitor_error"]}')
        if process.returncode or 'panicked at' in stderr or 'tempest-perf-failed' in stderr:
            raise RuntimeError(f'{scenario}: exit={process.returncode}\n{stderr}')
        lines = [line.removeprefix('tempest-measure-json ') for line in stderr.splitlines()
                 if line.startswith('tempest-measure-json ')]
        if len(lines) != 1:
            raise RuntimeError(f'{scenario}: expected exactly one measurement record; see {log}')
        value = json.loads(lines[0])
        if value['submission_errors']:
            raise RuntimeError(f'submission failed: {value["submission_errors"]}')
        refresh = value['refresh_ms']
        if refresh is None or refresh_ms is None or abs(refresh - refresh_ms) > 0.1:
            raise RuntimeError(f'{scenario}: window refresh={refresh} ms; main display requires {refresh_ms} ms')
        return value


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
    for name in ['completion_response_ms', 'completion_show_ms', 'completion_accept_ms',
                 'completion_resolve_ms', 'completion_doc_show_ms']:
        samples = numbers(record.get(name))
        if not samples:
            malformed('missing informational reading: ' + name)
        values[name] = max(samples)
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
        def mark(value, name):
            matches = [m['resident_mb'] for m in value['memory'] if m['name'] == name]
            if len(matches) != 1:
                raise RuntimeError('memory mark missing or duplicated: ' + name)
            return matches[0]
        values.update(source_tabs_resident=mark(source, 'source-tabs'),
                      performance_tabs_resident=mark(performance, 'performance-tabs'),
                      closed_tabs_resident_over_idle=mark(source, 'closed-tabs') - mark(source, 'interactive'))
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
        for name in ['replace_all', 'replace_all_line_start']:
            reading = find.get(name)
            if reading is not None:
                if reading.get('match_count', 0) <= 0:
                    raise RuntimeError(name + ' requires a non-zero match count')
                values[name + '_ms'] = reading['apply_ms']
                values[name + '_undo_ms'] = reading['undo_ms']
                values[name + '_match_count'] = reading['match_count']
    return values


def compare(limits, values):
    rows, missed = [], False
    for name, (limit, unit) in limits.items():
        value = values.get(name)
        if value is None:
            status = 'NOT MEASURED' if name in {'signature_keystroke_p95', 'usage_keystroke_p95', 'symbol_keystroke_p95', 'structure_results_p95', 'completion_keystroke_p95', 'completion_filter_p95'} else 'pending user run' if name == 'keystroke_submitted_p95' else 'not built yet'
            rows.append(f'{name} | {limit:g} {unit} | n/a | {status}')
            continue
        met = value == limit if name == 'folder_listings_before_interactive' else value < limit if name == 'input_frame_max' else value <= limit
        missed |= not met
        rows.append(f'{name} | {limit:g} {unit} | {value:.3f} {unit} | {"met" if met else "missed"}')
    for name, threshold in [('usage_kept_keystroke_p95', None), ('signature_show_ms', 16),
                            ('usage_apply_ms', 16), ('usage_response_ms', 500),
                            ('hover_show_ms', 16), ('hover_show_large_ms', 16), ('hover_sweep_frame_max', 16),
                            ('structure_open_ms', 1000), ('workspace_symbol_results_p95', 1000),
                            ('completion_response_ms', 500), ('completion_show_ms', 16),
                            ('completion_accept_ms', 16), ('completion_resolve_ms', 500),
                            ('completion_doc_show_ms', 16)]:
        if name in values:
            note = 'informational'
            if threshold is not None:
                note += f'; {"above report threshold" if values[name] > threshold else "report above"} {threshold} ms'
            rows.append(f'{name} | informational | {values[name]:.3f} ms | {note}')
        elif name in {'hover_show_ms', 'hover_show_large_ms', 'hover_sweep_frame_max'} and values.get('hover_not_run_reason'):
            rows.append(f'{name} | informational | NOT RUN | {values["hover_not_run_reason"]}')
    for name in ['occurrence_caret_keystroke_p95', 'capped_caret_keystroke_p95']:
        if name in values:
            note = 'informational; investigate above 50 ms' if name == 'capped_caret_keystroke_p95' and values[name] > 50 else 'informational'
            rows.append(f'{name} | informational | {values[name]:.3f} ms | {note}')
    for name, threshold, unit in [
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
    return rows, missed


def main():
    if len(sys.argv) < 2:
        raise SystemExit('Usage: scripts/perf.sh <label> [perf-open perf-tree perf-file perf-memory perf-busy perf-palette perf-carets perf-find perf-lsp perf-completion]')
    label, scenarios = sys.argv[1], sys.argv[2:] or ['perf-open', 'perf-tree', 'perf-file', 'perf-memory', 'perf-busy', 'perf-palette', 'perf-carets', 'perf-find', 'perf-lsp', 'perf-completion']
    if Path(label).name != label or label in ['.', '..'] or not set(scenarios) <= {'perf-open', 'perf-tree', 'perf-file', 'perf-memory', 'perf-busy', 'perf-palette', 'perf-carets', 'perf-find', 'perf-lsp', 'perf-completion'}:
        raise SystemExit('invalid label or scenario')
    destination = ROOT / 'target/perf' / label
    destination.mkdir(parents=True)
    table_path = destination.parent / f'{label}.txt'
    try:
        inherited_names()
        with frozen_binary('TEMPEST_PERF_BINARY') as identity:
            table, missed = run_set(destination, scenarios, identity)
        table_path.write_text(table)
    except (RuntimeError, subprocess.SubprocessError, OSError, KeyError, ValueError) as error:
        (destination.parent / f'{label}.failed.txt').write_text(f'no table: {error}\n')
        raise
    print(table, end='')
    return int(missed)


def run_set(destination, scenarios, identity):
    display = command('/usr/sbin/system_profiler', 'SPDisplaysDataType')
    (destination / 'displays.txt').write_text(display + '\n')
    display_name, hz = main_display(display)
    refresh_ms = 1000 / hz
    if not (ROOT/'target/perf-window-state').exists() or (ROOT/'target/perf-window-state').stat().st_mtime < (ROOT/'scripts/perf-window-state.swift').stat().st_mtime:
        subprocess.run(['/usr/bin/swiftc',str(ROOT/'scripts/perf-window-state.swift'),'-o',str(ROOT/'target/perf-window-state')],check=True)
    if command('git', '-C', str(LARGE), 'rev-parse', 'HEAD') != PIN:
        raise RuntimeError('large fixture commit mismatch')
    if command('git', '-C', str(LARGE), 'status', '--porcelain'):
        raise RuntimeError('large fixture is modified')
    limits = {name: (float(value), unit) for name, value, unit in
              (line.split() for line in (ROOT / 'scripts/perf-targets.txt').read_text().splitlines())}
    large = sample = tree = busy = palette = carets = find = lsp = completion = None
    files = []
    memory = {}
    with tempfile.TemporaryDirectory(prefix='Dự án thử ', dir='/tmp') as copy:
        fixture = Path(copy, 'ts-sample')
        shutil.copytree(ROOT / 'fixtures/ts-sample', fixture, symlinks=True)
        for scenario in scenarios:
            if scenario == 'perf-file':
                for name, path, file in [('checker', LARGE, 'src/compiler/checker.ts'),
                                         ('typescript', fixture, 'perf/typescript.js'),
                                         ('minified', fixture, 'perf/min.js'),
                                         ('huge', fixture, 'perf/huge.js')]:
                    for attempt in [1, 2]:
                        result = run(scenario, path, destination / f'{scenario}-{name}-{attempt}.log', identity, file, refresh_ms=refresh_ms)
                    files.append((name, result))
                continue
            for kind, path in [('large', LARGE), *([('sample', fixture)] if scenario in ['perf-open', 'perf-memory'] else [])]:
                for attempt in [1, 2]:
                    result = run(scenario, path, destination / f'{scenario}-{kind}-{attempt}.log', identity,
                                 memory=kind if scenario == 'perf-memory' else None, refresh_ms=refresh_ms)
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
                else: tree = result
    if command('git', '-C', str(LARGE), 'status', '--porcelain'):
        raise RuntimeError('large fixture changed during scenario')
    rows, missed = compare(limits, readings(large, sample, tree, files, (memory['large'], memory['sample']) if memory else (), busy, palette=palette, carets=carets, find=find, lsp=lsp, completion=completion))
    return table_header(display_name, hz, identity) + '\n'.join(rows) + '\n', missed


def table_header(display, hz, identity):
    return (f'{display} main {hz:g} Hz; warm second run; '
            f'binary={identity["binary"]}; sha256={identity["sha256"]}\n'
            'name | limit | measured | verdict\n')


if __name__ == '__main__':
    try:
        sys.exit(main())
    except (RuntimeError, subprocess.SubprocessError, OSError, KeyError, ValueError) as error:
        raise SystemExit(str(error))
