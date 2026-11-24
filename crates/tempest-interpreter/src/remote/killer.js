// tempest killer
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const token = process.argv[1];
if (!/^[a-f0-9]{32}$/.test(token ?? '')) process.exit(125);
const base = path.join(os.tmpdir(), 'tempest-' + token);
const pidFile = base + '.pid';
const cancelFile = base + '.cancel';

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
    const match = /^G ([1-9][0-9]{0,9})$/.exec(data.toString('utf8', 0, length));
    const group = match ? Number(match[1]) : 0;
    return group > 1 && group <= 2147483647 ? group : null;
  } finally {
    fs.closeSync(fd);
  }
}

const group = readGroup();
if (group === null) process.exit(0);

function signalGroup(signal) {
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

const deadline = process.hrtime.bigint() + 2_000_000_000n;
function poll() {
  if (!signalGroup(0)) {
    cleanup();
  } else if (process.hrtime.bigint() >= deadline) {
    signalGroup('SIGKILL');
    cleanup();
  } else {
    setTimeout(poll, 25);
  }
}

signalGroup('SIGTERM');
poll();
