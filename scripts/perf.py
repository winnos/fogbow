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

ROOT = Path(__file__).resolve().parent.parent
PIN = 'c63de15a992d37f0d6cec03ac7631872838602cb'
LARGE = ROOT / 'fixtures/large/TypeScript'


def command(*args):
    return subprocess.check_output(args, text=True).strip()


def machine_snapshot():
    # ucomm is the kernel accounting name; comm can contain rewritten argv.
    return {'at_ns': time.time_ns(),
            'load': command('/usr/sbin/sysctl', '-n', 'vm.loadavg'),
            'processes': command('/bin/ps', '-axo', 'pid,ppid,pcpu,ucomm')}


def run(scenario, fixture, log, file=None, memory=None):
    with tempfile.TemporaryDirectory(prefix='tempest-perf-runtime-') as runtime:
        Path(runtime, 'trust.json').write_text('[]\n')
        env = {**os.environ, 'TEMPEST_SCENE': scenario, 'TEMPEST_MEASURE': '1',
               'TEMPEST_APPEARANCE': 'dark', 'TMPDIR': runtime}
        if file:
            env['TEMPEST_PERF_FILE'] = file
        if memory:
            env['TEMPEST_PERF_MEMORY_KIND'] = memory
        context = {'thermal_before': command('/usr/bin/pmset', '-g', 'therm'),
                   'top_before': command('/usr/bin/top', '-l', '1', '-n', '15', '-o', 'cpu',
                                         '-stats', 'pid,cpu,time,threads,state'),
                   'samples': [machine_snapshot()]}
        finished = threading.Event()
        def monitor():
            try:
                while not finished.is_set():
                    context['samples'].append(machine_snapshot())
                    finished.wait(2)
            except (OSError, subprocess.SubprocessError) as error:
                context['monitor_error'] = str(error)
        env['TEMPEST_PROCESS_START_NS'] = str(time.time_ns())
        process = subprocess.Popen([str(ROOT / 'target/release/tempest'), str(fixture)],
                                   env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        context['pid'] = process.pid
        observer = threading.Thread(target=monitor)
        observer.start()
        try:
            stdout, stderr = process.communicate(timeout=45)
            result = subprocess.CompletedProcess(process.args, process.returncode, stdout, stderr)
        finally:
            if process.poll() is None:
                process.kill()
                stdout, stderr = process.communicate()
                log.write_text(stdout + stderr)
            finished.set()
            observer.join()
            context['samples'].append(machine_snapshot())
            context['thermal_after'] = command('/usr/bin/pmset', '-g', 'therm')
            log.with_suffix('.machine.json').write_text(json.dumps(context, indent=2) + '\n')
        if 'monitor_error' in context:
            raise RuntimeError(f'machine load monitoring failed: {context["monitor_error"]}')
        log.write_text(result.stdout + result.stderr)
        if result.returncode or 'panicked at' in result.stderr or 'tempest-perf-failed' in result.stderr:
            raise RuntimeError(f'{scenario}: exit={result.returncode}\n{result.stderr}')
        lines = [line.removeprefix('tempest-measure-json ') for line in result.stderr.splitlines()
                 if line.startswith('tempest-measure-json ')]
        if len(lines) != 1:
            raise RuntimeError(f'{scenario}: expected exactly one measurement record; see {log}')
        value = json.loads(lines[0])
        if value['submission_errors']:
            raise RuntimeError(f'submission failed: {value["submission_errors"]}')
        refresh = value['refresh_ms']
        if refresh is None or abs(refresh - 10) > 0.1:
            raise RuntimeError(f'{scenario}: window refresh={refresh} ms; requires main DELL P2425H at 100 Hz')
        return value


def readings(large, sample, tree, files=(), memory=()):
    values = {}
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
    scrolls = [value for value in [tree, *(v for _, v in files)] if value]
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
    return values


def compare(limits, values):
    rows, missed = [], False
    for name, (limit, unit) in limits.items():
        value = values.get(name)
        if value is None:
            rows.append(f'{name} | {limit:g} {unit} | n/a | not built yet')
            continue
        met = value == limit if name == 'folder_listings_before_interactive' else value < limit if name == 'input_frame_max' else value <= limit
        missed |= not met
        rows.append(f'{name} | {limit:g} {unit} | {value:.3f} {unit} | {"met" if met else "missed"}')
    return rows, missed


def main():
    if len(sys.argv) < 2:
        raise SystemExit('Usage: scripts/perf.sh <label> [perf-open perf-tree perf-file perf-memory]')
    label, scenarios = sys.argv[1], sys.argv[2:] or ['perf-open', 'perf-tree', 'perf-file', 'perf-memory']
    if Path(label).name != label or label in ['.', '..'] or not set(scenarios) <= {'perf-open', 'perf-tree', 'perf-file', 'perf-memory'}:
        raise SystemExit('invalid label or scenario')
    destination = ROOT / 'target/perf' / label
    destination.mkdir(parents=True, exist_ok=True)
    display = command('/usr/sbin/system_profiler', 'SPDisplaysDataType')
    (destination / 'displays.txt').write_text(display + '\n')
    dell = display.split('DELL P2425H:', 1)[-1].split('DELL P2319H:', 1)[0]
    if 'DELL P2425H:' not in display or '100.00Hz' not in dell or 'Main Display: Yes' not in dell:
        raise SystemExit('Requires main DELL P2425H at 100 Hz; ask coordinator before measuring')
    if command('git', '-C', str(LARGE), 'rev-parse', 'HEAD') != PIN:
        raise SystemExit('large fixture commit mismatch')
    if command('git', '-C', str(LARGE), 'status', '--porcelain'):
        raise SystemExit('large fixture is modified')
    limits = {name: (float(value), unit) for name, value, unit in
              (line.split() for line in (ROOT / 'scripts/perf-targets.txt').read_text().splitlines())}
    large = sample = tree = None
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
                        result = run(scenario, path, destination / f'{scenario}-{name}-{attempt}.log', file)
                    files.append((name, result))
                continue
            for kind, path in [('large', LARGE), *([('sample', fixture)] if scenario in ['perf-open', 'perf-memory'] else [])]:
                for attempt in [1, 2]:
                    result = run(scenario, path, destination / f'{scenario}-{kind}-{attempt}.log',
                                 memory=kind if scenario == 'perf-memory' else None)
                if scenario == 'perf-open':
                    if kind == 'large': large = result
                    else: sample = result
                elif scenario == 'perf-memory': memory[kind] = result
                else: tree = result
    if command('git', '-C', str(LARGE), 'status', '--porcelain'):
        raise SystemExit('large fixture changed during scenario')
    rows, missed = compare(limits, readings(large, sample, tree, files, (memory['large'], memory['sample']) if memory else ()))
    table = 'DELL P2425H main 100 Hz; release; warm second run\nname | limit | measured | verdict\n' + '\n'.join(rows) + '\n'
    (ROOT / 'target/perf' / f'{label}.txt').write_text(table)
    print(table, end='')
    return int(missed)


if __name__ == '__main__':
    try:
        sys.exit(main())
    except (RuntimeError, subprocess.SubprocessError, OSError, KeyError, ValueError) as error:
        raise SystemExit(str(error))
