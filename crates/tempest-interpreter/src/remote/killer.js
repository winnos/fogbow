// tempest killer
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const token = process.argv[1];
if (!/^[a-f0-9]{32}$/.test(token ?? '')) process.exit(125);
const base = path.join(os.tmpdir(), 'tempest-' + token);
const pidFile = base + '.pid';
const cancelFile = base + '.cancel';
const LAUNCHING = Symbol();

try {
  fs.closeSync(fs.openSync(cancelFile, 'wx', 0o600));
} catch (error) {
  if (error.code !== 'EEXIST') throw error;
}

function readGroup() {
  const { O_RDONLY, O_NOFOLLOW, O_NONBLOCK } = fs.constants;
  let fd;
  try {
    fd = fs.openSync(pidFile, O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
  } catch (error) {
    if (['ENOENT', 'ELOOP', 'EACCES'].includes(error.code)) return null;
    throw error;
  }
  try {
    const stat = fs.fstatSync(fd);
    if (!stat.isFile() || stat.uid !== process.getuid()) return null;
    const data = Buffer.alloc(16);
    const length = fs.readSync(fd, data);
    // The launcher can be between opening or truncating the file and writing it.
    if (length === 0) return LAUNCHING;
    const match = /^([LG]) ([1-9][0-9]{0,9})$/.exec(data.toString('utf8', 0, length));
    if (!match) return null;
    const pid = Number(match[2]);
    if (pid <= 1 || pid > 2147483647) return null;
    return match[1] === 'L' ? LAUNCHING : pid;
  } finally {
    fs.closeSync(fd);
  }
}

function signalGroup(group, signal) {
  try {
    process.kill(-group, signal);
    return true;
  } catch (error) {
    // Darwin also reports EPERM when only zombies remain in our group.
    if (error.code === 'ESRCH' || (process.platform === 'darwin' && error.code === 'EPERM')) {
      return false;
    }
    throw error;
  }
}

function cleanup() {
  for (const file of [pidFile, cancelFile]) {
    try {
      fs.unlinkSync(file);
    } catch (error) {
      if (error.code !== 'ENOENT') throw error;
    }
  }
}

function poll(group, deadline) {
  if (!signalGroup(group, 0)) {
    cleanup();
  } else if (process.hrtime.bigint() >= deadline) {
    signalGroup(group, 'SIGKILL');
    cleanup();
  } else {
    setTimeout(poll, 25, group, deadline);
  }
}

function waitForGroup(deadline) {
  const group = readGroup();
  if (group === null) return;
  if (group === LAUNCHING) {
    if (process.hrtime.bigint() >= deadline) {
      process.exitCode = 1;
    } else {
      setTimeout(waitForGroup, 50, deadline);
    }
    return;
  }
  const killDeadline = process.hrtime.bigint() + 2_000_000_000n;
  signalGroup(group, 'SIGTERM');
  poll(group, killDeadline);
}

waitForGroup(process.hrtime.bigint() + 3_000_000_000n);
