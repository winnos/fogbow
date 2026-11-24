"""Capture only the app-owned window; build the release binary before running."""
from pathlib import Path
import json
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parent.parent
BINARY = ROOT / 'target/release/tempest'
READY = re.compile(r'^tempest-scene-ready pid=(\d+) window=(\d+) scale=([0-9.]+)$', re.M)


def check_size(path, scale, bounds):
    if not math.isfinite(scale) or scale <= 0:
        raise RuntimeError(f'invalid display scale: {scale}')
    values = [bounds.get(key) for key in ['X', 'Y', 'Width', 'Height']]
    if not all(isinstance(value, (int, float)) and math.isfinite(value) for value in values) or values[2] <= 0 or values[3] <= 0:
        raise RuntimeError(f'invalid owned-window bounds: {bounds}')
    if values[2:] != [1440, 900]:
        raise RuntimeError(f'{path}: owned-window size {values[2]}x{values[3]}, expected 1440x900 points')
    output = subprocess.check_output(['/usr/bin/sips', '-g', 'pixelWidth', '-g', 'pixelHeight', str(path)], text=True)
    dimensions = tuple(int(re.search(key + r':\s*(\d+)', output)[1]) for key in ['pixelWidth', 'pixelHeight'])
    expected = (round(values[2] * scale), round(values[3] * scale))
    if dimensions != expected:
        raise RuntimeError(f'{path}: size {dimensions[0]}x{dimensions[1]}, expected {expected[0]}x{expected[1]} (scale {scale})')
    print(f'{path}: {dimensions[0]}x{dimensions[1]} scale={scale} bounds={json.dumps(bounds, sort_keys=True)}', flush=True)
    return dimensions


def capture(label, scene, appearance):
    destination = ROOT / 'target/shots' / label
    destination.mkdir(parents=True, exist_ok=True)
    log_path = destination / f'{scene}-{appearance}.log'
    shot_path = destination / f'{scene}-{appearance}.png'
    bounds_path = shot_path.with_suffix('.capture.json')
    shot_path.unlink(missing_ok=True)
    bounds_path.unlink(missing_ok=True)
    base = Path('/tmp/tempest-check')
    base.mkdir(parents=True, exist_ok=True)
    # Apple's Swift driver traps when TMPDIR itself contains Vietnamese letters.
    # Keep the fixture path adversarial and the separately cleaned runtime ASCII.
    with tempfile.TemporaryDirectory(prefix='Dự án thử ', dir=base) as directory, \
            tempfile.TemporaryDirectory(prefix='tempest-runtime-', dir=base) as runtime_directory:
        work = Path(directory)
        fixture = work / 'ts-sample'
        shutil.copytree(ROOT / 'fixtures/ts-sample', fixture, symlinks=True)
        env = {**os.environ, 'TEMPEST_SCENE': scene, 'TEMPEST_APPEARANCE': appearance, 'TMPDIR': runtime_directory}
        if scene.startswith('completion-') or scene == 'snippet-session':
            protocol_path = destination / f'{scene}-{appearance}.lsp.jsonl'
            protocol_path.unlink(missing_ok=True)
            env['TEMPEST_LSP_LOG'] = str(protocol_path)
        if scene == 'status-not-found':
            env['PATH'] = '/usr/bin:/bin'
        with log_path.open('w') as log:
            process = subprocess.Popen([str(BINARY), str(fixture)], env=env, stdout=log, stderr=subprocess.STDOUT)
            try:
                deadline = time.monotonic() + 35
                while True:
                    text = log_path.read_text()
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
                metadata = {**owned, 'scale': scale, 'scene': scene, 'appearance': appearance}
                bounds_path.write_text(json.dumps(metadata, indent=2) + '\n')
                result = subprocess.run(['/usr/sbin/screencapture', '-x', '-o', '-l', window, str(shot_path)], capture_output=True, text=True)
                if result.returncode or not shot_path.is_file():
                    raise RuntimeError('Screen Recording capture refused; grant permission to this terminal or run scripts/shots.sh yourself.\n' + result.stderr)
                metadata['pixels'] = check_size(shot_path, scale, owned['bounds'])
                bounds_path.write_text(json.dumps(metadata, indent=2) + '\n')
                if process.poll() is not None:
                    raise RuntimeError(f'app exited during capture: {log_path}')
                if 'panicked at' in log_path.read_text():
                    raise RuntimeError(f'app panic: {log_path}')
            finally:
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()


def main():
    if len(sys.argv) < 2 or not re.fullmatch(r'[A-Za-z0-9_-]+', sys.argv[1]):
        raise RuntimeError('usage: scripts/shots.sh <label> [scene…]')
    if not BINARY.is_file():
        raise RuntimeError('build first: cargo build --release -p tempest')
    available = subprocess.check_output([str(BINARY), '--list-scenes'], env={k: v for k, v in os.environ.items() if k != 'TEMPEST_SCENE'}, text=True).splitlines()
    scenes = sys.argv[2:] or [scene for scene in available if not scene.startswith('perf-')]
    for scene in scenes:
        if scene not in available:
            raise RuntimeError(f'unknown scene {scene!r}; available scenes: {", ".join(available)}')
        for appearance in ['dark', 'light']:
            capture(sys.argv[1], scene, appearance)


if __name__ == '__main__':
    try:
        main()
    except (RuntimeError, OSError, subprocess.SubprocessError) as error:
        print(error, file=sys.stderr)
        sys.exit(1)
