"""Capture only the app-owned window; build the release binary before running."""
from pathlib import Path
import json
import math
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from perf import frozen_binary, inherited_names

ROOT = Path(__file__).resolve().parent.parent
READY = re.compile(r'^fogbow-scene-ready pid=(\d+) window=(\d+) scale=([0-9.]+)$', re.M)


def scene_project(scene, directory):
    if scene in ('welcome', 'welcome-search', 'welcome-empty'):
        return None
    if scene == 'quality-prettier-live':
        # Mirror sigterm_reaps_a_running_prettier_process_group in
        # crates/fogbow/tests/native-scenes.rs, which builds this fixture in Rust.
        project = directory / 'prettier-project'
        bin_dir = project / 'node_modules/.bin'
        bin_dir.mkdir(parents=True)
        (project / 'package.json').write_text('{"devDependencies":{"prettier":"3.9.10"}}')
        (project / 'prettier.ts').write_text('let a=1;\n')
        for name, script in (
            ('node', '#!/bin/sh\nexit 0\n'),
            ('prettier', '#!/bin/sh\n/bin/sleep 60 &\nprintf \'%s %s\\n\' "$$" "$!" > pids\nwait\n'),
        ):
            executable = bin_dir / name
            executable.write_text(script)
            executable.chmod(0o755)
        return project
    if scene in ('extract-component-dialog', 'extract-component-telex',
                 'react-convert-preview', 'react-convert-refused'):
        project = shutil.copytree(ROOT / 'fixtures' / 'react-sample', directory / 'react-sample',
                                  symlinks=True)
        (project / 'node_modules').symlink_to(ROOT / 'fixtures' / 'ts-sample' / 'node_modules',
                                             target_is_directory=True)
        return project
    if scene.startswith('web-'):
        ignore = None if scene.endswith('-live') else shutil.ignore_patterns('node_modules')
        fixture = 'tailwind-v4' if scene.startswith('web-tailwind-') else 'web-sample'
        return shutil.copytree(ROOT / 'fixtures' / fixture, directory / fixture,
                               symlinks=True, ignore=ignore)
    if scene.startswith('fw-'):
        if scene == 'fw-settings-frameworks' and not (ROOT / 'fixtures' / 'alias-sample').is_dir():
            return shutil.copytree(ROOT / 'fixtures' / 'vue-sample', directory / 'vue-sample',
                                   symlinks=True, ignore=shutil.ignore_patterns('node_modules'))
        fixtures = (
            (('fw-vue-',), 'vue-sample'),
            (('fw-angular-',), 'angular-sample'),
            (('fw-svelte-', 'fw-sveltekit-'), 'svelte-sample'),
            (('fw-alias-', 'fw-settings-frameworks'), 'alias-sample'),
            (('fw-npm-',), 'npm-hints-sample'),
            (('fw-watchers-',), 'watchers-sample'),
        )
        for prefixes, fixture in fixtures:
            if scene.startswith(prefixes):
                project = shutil.copytree(ROOT / 'fixtures' / fixture, directory / fixture,
                                          symlinks=True, ignore=shutil.ignore_patterns('node_modules'))
                if scene == 'fw-svelte-server-live':
                    modules = ROOT / 'fixtures/frameworks-live/svelte/node_modules'
                    (project / 'node_modules').symlink_to(modules, target_is_directory=True)
                return project
        raise ValueError(f'unknown framework scene fixture: {scene}')
    if scene.startswith('scopes-'):
        fixture = 'scopes-sample'
        return shutil.copytree(ROOT / 'fixtures' / fixture, directory / fixture, symlinks=True)
    if scene.startswith('status-items'):
        fixture = 'status-items-sample'
        return shutil.copytree(ROOT / 'fixtures' / fixture, directory / fixture, symlinks=True)
    if scene.startswith('py-') or scene in ('toml-structure', 'yaml-structure', 'md-structure'):
        return shutil.copytree(ROOT / 'fixtures' / 'python-sample', directory / 'python-sample',
                               symlinks=True)
    if scene.startswith('rust-'):
        fixture = 'rust-sample'
        return shutil.copytree(ROOT / 'fixtures' / fixture, directory / fixture,
                               symlinks=True, ignore=shutil.ignore_patterns('target'))
    if scene.startswith('agent-'):
        fixture = 'agent-chat-sample'
        return shutil.copytree(ROOT / 'fixtures' / fixture, directory / fixture, symlinks=True)
    name = 'eslint-flat' if scene == 'quality-worker-live' else 'ts-sample'
    return shutil.copytree(ROOT / 'fixtures' / name, directory / name, symlinks=True)


def prepare_rust_run_gutter(project, bin_dir):
    metadata = {
        'workspace_root': str(project),
        'packages': [{
            'name': 'rust-sample',
            'manifest_path': str(project / 'Cargo.toml'),
            'targets': [{
                'name': 'rust_sample',
                'kind': ['lib'],
                'src_path': str(project / 'src/lib.rs'),
            }, {
                'name': 'rust-sample',
                'kind': ['bin'],
                'src_path': str(project / 'src/main.rs'),
            }],
        }],
    }
    cargo = bin_dir / 'cargo'
    cargo.write_text("#!/bin/sh\n[ \"$1\" = metadata ] || exit 1\n"
                     f"printf '%s\\n' {shlex.quote(json.dumps(metadata))}\n")
    cargo.chmod(0o755)


def scene_capture_size(scene):
    if scene == 'settings-debugger-small':
        return (640, 320)
    if scene in ('header-narrow', 'header-overflow-menu'):
        return (640, 900)
    if scene in ('status-items-narrow', 'status-items-overflow-menu'):
        return (472, 900)
    return (1440, 900)


def check_size(path, scale, bounds, expected):
    if not math.isfinite(scale) or scale <= 0:
        raise RuntimeError(f'invalid display scale: {scale}')
    values = [bounds.get(key) for key in ['X', 'Y', 'Width', 'Height']]
    if not all(isinstance(value, (int, float)) and math.isfinite(value) for value in values) or values[2] <= 0 or values[3] <= 0:
        raise RuntimeError(f'invalid owned-window bounds: {bounds}')
    if tuple(values[2:]) != expected:
        raise RuntimeError(f'{path}: owned-window size {values[2]}x{values[3]}, expected {expected[0]}x{expected[1]} points')
    output = subprocess.check_output(['/usr/bin/sips', '-g', 'pixelWidth', '-g', 'pixelHeight', str(path)], text=True)
    dimensions = tuple(int(re.search(key + r':\s*(\d+)', output)[1]) for key in ['pixelWidth', 'pixelHeight'])
    expected_pixels = (round(expected[0] * scale), round(expected[1] * scale))
    if dimensions != expected_pixels:
        raise RuntimeError(f'{path}: size {dimensions[0]}x{dimensions[1]}, expected {expected_pixels[0]}x{expected_pixels[1]} (scale {scale})')
    print(f'{path}: {dimensions[0]}x{dimensions[1]} scale={scale} bounds={json.dumps(bounds, sort_keys=True)}', flush=True)
    return dimensions


def capture(destination, scene, appearance, identity, inherited):
    log_path = destination / f'{scene}-{appearance}.log'
    shot_path = destination / f'{scene}-{appearance}.png'
    bounds_path = shot_path.with_suffix('.capture.json')
    base = Path('/tmp/fogbow-check')
    base.mkdir(parents=True, exist_ok=True)
    # Apple's Swift driver traps when TMPDIR itself contains Vietnamese letters.
    # Keep the fixture path adversarial and the separately cleaned runtime ASCII.
    with tempfile.TemporaryDirectory(prefix='Dự án thử ', dir=base) as directory, \
            tempfile.TemporaryDirectory(prefix='fogbow-runtime-', dir=base) as runtime_directory:
        args = [identity['binary']]
        fixture = scene_project(scene, Path(directory))
        if fixture is not None:
            args.append(str(fixture))
        settings = {'FOGBOW_SCENE': scene, 'FOGBOW_APPEARANCE': appearance, 'TMPDIR': runtime_directory}
        if scene.startswith('completion-') or scene == 'snippet-session':
            protocol_path = destination / f'{scene}-{appearance}.lsp.jsonl'
            settings['FOGBOW_LSP_LOG'] = str(protocol_path)
        if scene in ('status-not-found', 'structure-no-server'):
            settings['PATH'] = '/usr/bin:/bin'
        if scene.startswith('rust-'):
            bin_dir = Path(directory) / 'bin'
            bin_dir.mkdir()
            settings['PATH'] = os.pathsep.join((str(bin_dir), '/usr/bin', '/bin'))
            if scene == 'rust-run-gutter':
                prepare_rust_run_gutter(fixture, bin_dir)
        provenance = {**identity, 'inherited_names': inherited, 'settings': settings}
        log_path.with_suffix('.environment.json').write_text(json.dumps(provenance, indent=2) + '\n')
        with log_path.with_suffix('.stdout').open('xb') as out, log_path.with_suffix('.stderr').open('xb') as err:
            process = subprocess.Popen(args,
                                       env={**os.environ, **settings}, stdout=out, stderr=err)
            try:
                deadline = time.monotonic() + 35
                while True:
                    text = log_path.with_suffix('.stdout').read_text(errors='replace') + log_path.with_suffix('.stderr').read_text(errors='replace')
                    match = READY.search(text)
                    if match:
                        break
                    if process.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError(f'{scene}/{appearance}: app exited or timed out waiting for ready line:\n{text}')
                    time.sleep(0.05)
                pid, window, scale = int(match[1]), match[2], float(match[3])
                if pid != process.pid:
                    raise RuntimeError(f'wrong ready pid: {pid}, expected {process.pid}')
                # Recheck ownership immediately before capture. Never capture the desktop.
                owned = json.loads(subprocess.check_output(['/usr/bin/swift', str(ROOT / 'scripts/window-id.swift'), '--bounds', str(pid)], text=True))
                if str(owned['window']) != window or owned['pid'] != pid:
                    raise RuntimeError(f'wrong capture window: ready={window}, owned={owned}')
                metadata = {**owned, **provenance, 'scale': scale, 'scene': scene, 'appearance': appearance}
                bounds_path.write_text(json.dumps(metadata, indent=2) + '\n')
                result = subprocess.run(['/usr/sbin/screencapture', '-x', '-o', '-l', window, str(shot_path)], capture_output=True, text=True)
                if result.returncode or not shot_path.is_file():
                    raise RuntimeError('Screen Recording capture refused; grant permission to this terminal or run scripts/shots.sh yourself.\n' + result.stderr)
                metadata['pixels'] = check_size(shot_path, scale, owned['bounds'], scene_capture_size(scene))
                bounds_path.write_text(json.dumps(metadata, indent=2) + '\n')
                if process.poll() is not None:
                    raise RuntimeError(f'app exited during capture: {log_path}')
                if 'panicked at' in log_path.with_suffix('.stderr').read_text(errors='replace'):
                    raise RuntimeError(f'app panic: {log_path}')
            finally:
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
                log_path.write_bytes(log_path.with_suffix('.stdout').read_bytes() +
                                     log_path.with_suffix('.stderr').read_bytes())


def main():
    if len(sys.argv) < 2 or not re.fullmatch(r'[A-Za-z0-9_-]+', sys.argv[1]):
        raise RuntimeError('usage: scripts/shots.sh <label> [scene…]')
    destination = ROOT / 'target/shots' / sys.argv[1]
    destination.mkdir(parents=True)
    inherited = inherited_names()
    with frozen_binary('FOGBOW_SHOTS_BINARY') as identity:
        available = subprocess.check_output([identity['binary'], '--list-scenes'], env={k: v for k, v in os.environ.items() if k != 'FOGBOW_SCENE'}, text=True).splitlines()
        scenes = sys.argv[2:] or [scene for scene in available
                                  if not scene.startswith('perf-') and scene != 'rust-server-live']
        for scene in scenes:
            if scene not in available:
                raise RuntimeError(f'unknown scene {scene!r}; available scenes: {", ".join(available)}')
            if scene == 'rust-server-live':
                raise RuntimeError(f'{scene} is only available to native lifecycle tests')
            for appearance in ['dark', 'light']:
                capture(destination, scene, appearance, identity, inherited)


if __name__ == '__main__':
    try:
        main()
    except (RuntimeError, OSError, subprocess.SubprocessError) as error:
        print(error, file=sys.stderr)
        sys.exit(1)
