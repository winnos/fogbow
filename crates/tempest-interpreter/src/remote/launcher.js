// tempest launcher
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawn } = require('node:child_process');

const [, token, program, ...args] = process.argv;
if (!/^[a-f0-9]{32}$/.test(token ?? '')) process.exit(125);
const base = path.join(os.tmpdir(), 'tempest-' + token);
const pidFile = base + '.pid';
const cancelFile = base + '.cancel';

let pidFd;
try {
  pidFd = fs.openSync(pidFile, 'wx', 0o600);
} catch (error) {
  if (error.code === 'EEXIST') process.exit(125);
  throw error;
}

function remove(file) {
  try {
    fs.unlinkSync(file);
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
  }
}

function cleanup() {
  remove(pidFile);
  remove(cancelFile);
}

fs.writeSync(pidFd, 'L ' + process.pid, 0, 'utf8');
if (fs.existsSync(cancelFile)) {
  fs.closeSync(pidFd);
  cleanup();
  process.exit(143);
}

const nodeDir = path.dirname(process.execPath);
process.env.PATH = process.env.PATH ? nodeDir + ':' + process.env.PATH : nodeDir;
const child = spawn(program, args, { detached: true, stdio: 'inherit' });
let escalation;

function signalGroup(signal) {
  try {
    process.kill(-child.pid, signal);
  } catch (error) {
    // Darwin also reports EPERM when only zombies remain in our group.
    if (error.code !== 'ESRCH' && !(process.platform === 'darwin' && error.code === 'EPERM')) {
      throw error;
    }
  }
}

child.once('error', (error) => {
  fs.writeSync(2, error.message.replace(/[\r\n]+/g, ' ') + '\n');
  cleanup();
  process.exitCode = 127;
});
child.once('exit', (code, signal) => {
  clearTimeout(escalation);
  signalGroup('SIGKILL');
  cleanup();
  process.exitCode = code ?? (128 + os.constants.signals[signal]);
});

try {
  if (child.pid !== undefined) {
    const group = 'G ' + child.pid;
    fs.ftruncateSync(pidFd, 0);
    fs.writeSync(pidFd, group, 0, 'utf8');
    if (fs.existsSync(cancelFile)) {
      signalGroup('SIGTERM');
      escalation = setTimeout(() => signalGroup('SIGKILL'), 2000);
    }
  }
} catch (error) {
  signalGroup('SIGKILL');
  cleanup();
  throw error;
} finally {
  fs.closeSync(pidFd);
}
