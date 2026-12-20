import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { chmod, copyFile, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const launcherSource = resolve(
  root,
  process.env.DESEGNOS_LAUNCHER_BINARY ?? 'target/debug/desegnos',
);

function cleanEnv(extra = {}) {
  const env = { ...process.env };
  for (const key of [
    'LIBGL_ALWAYS_SOFTWARE',
    'GALLIUM_DRIVER',
    'VK_DRIVER_FILES',
    'VK_ICD_FILENAMES',
    'DESEGNOS_SOFTWARE_RENDERING',
    'DESEGNOS_HARDWARE_RENDERING',
    'DESEGNOS_NATIVE_WAYLAND',
    'DESEGNOS_LAUNCHER_READY_FILE',
  ]) {
    delete env[key];
  }
  return { ...env, ...extra };
}

async function runCase(name, { args = [], env = {}, mockScript }) {
  const dir = await mkdtemp(join(tmpdir(), 'desegnos-launcher-test-'));
  try {
    const launcher = join(dir, 'desegnos');
    const mockEditor = join(dir, 'desegnos-gpui');
    const logFile = join(dir, 'invocations.jsonl');
    await copyFile(launcherSource, launcher);
    await chmod(launcher, 0o755);
    await writeFile(mockEditor, `#!/usr/bin/env node\n${mockScript}\n`);
    await chmod(mockEditor, 0o755);

    const result = spawnSync(launcher, args, {
      env: cleanEnv({ ...env, MOCK_LOG_FILE: logFile }),
      encoding: 'utf8',
    });
    assert.ifError(result.error);
    const raw = await readFile(logFile, 'utf8').catch(() => '');
    const calls = raw.trim() ? raw.trim().split('\n').map(line => JSON.parse(line)) : [];
    return { result, calls, name };
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

const recordCall = `
const fs = require('node:fs');
fs.appendFileSync(process.env.MOCK_LOG_FILE, JSON.stringify({
  args: process.argv.slice(2),
  env: {
    LIBGL_ALWAYS_SOFTWARE: process.env.LIBGL_ALWAYS_SOFTWARE ?? null,
    GALLIUM_DRIVER: process.env.GALLIUM_DRIVER ?? null,
    VK_DRIVER_FILES: process.env.VK_DRIVER_FILES ?? null,
    GDK_BACKEND: process.env.GDK_BACKEND ?? null,
    XDG_SESSION_TYPE: process.env.XDG_SESSION_TYPE ?? null,
    READY_FILE: process.env.DESEGNOS_LAUNCHER_READY_FILE ?? null,
  },
}) + '\\n');
`;

if (process.platform !== 'linux') {
  console.log('SKIP: linux-launcher probe only applies on Linux');
  process.exit(0);
}

// 1. Default launch is hardware-first
{
  const { result, calls } = await runCase('hardware-default', {
    args: ['--sample-arg'],
    mockScript: `${recordCall} process.exit(0);`,
  });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0].args, ['--sample-arg']);
  assert.equal(calls[0].env.LIBGL_ALWAYS_SOFTWARE, null);
  assert.equal(calls[0].env.GALLIUM_DRIVER, null);
  assert.equal(calls[0].env.VK_DRIVER_FILES, null);
  assert.ok(calls[0].env.READY_FILE, 'Hardware launch must provide a readiness marker path');
}

// 2. Explicit --software flag enables software mode and strips --software from forwarded args
{
  const { result, calls } = await runCase('explicit-software-flag', {
    args: ['--software', 'project.desegnos'],
    mockScript: `${recordCall} process.exit(0);`,
  });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0].args, ['project.desegnos']);
  assert.equal(calls[0].env.LIBGL_ALWAYS_SOFTWARE, '1');
  assert.equal(calls[0].env.GALLIUM_DRIVER, 'llvmpipe');
  assert.equal(calls[0].env.READY_FILE, null);
}

// 3. DESEGNOS_SOFTWARE_RENDERING=1 enables software mode; =0 stays hardware-first
{
  const on = await runCase('env-software-1', {
    env: { DESEGNOS_SOFTWARE_RENDERING: '1' },
    mockScript: `${recordCall} process.exit(0);`,
  });
  assert.equal(on.result.status, 0);
  assert.equal(on.calls.length, 1);
  assert.equal(on.calls[0].env.LIBGL_ALWAYS_SOFTWARE, '1');
  assert.equal(on.calls[0].env.GALLIUM_DRIVER, 'llvmpipe');

  const off = await runCase('env-software-0', {
    env: { DESEGNOS_SOFTWARE_RENDERING: '0' },
    mockScript: `${recordCall} process.exit(0);`,
  });
  assert.equal(off.result.status, 0);
  assert.equal(off.calls.length, 1);
  assert.equal(off.calls[0].env.LIBGL_ALWAYS_SOFTWARE, null);
  assert.equal(off.calls[0].env.GALLIUM_DRIVER, null);
}

// 4. Confirmed GPU startup failure retries once in software mode and succeeds
{
  const { result, calls } = await runCase('gpu-fallback-once', {
    mockScript: `${recordCall}
if (!process.env.LIBGL_ALWAYS_SOFTWARE) {
  process.stderr.write('Unable to init GPU context: NoSupportedDeviceFound\\n');
  process.exit(1);
}
process.exit(0);`,
  });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(calls.length, 2);
  assert.equal(calls[0].env.LIBGL_ALWAYS_SOFTWARE, null);
  assert.equal(calls[1].env.LIBGL_ALWAYS_SOFTWARE, '1');
  assert.equal(calls[1].env.GALLIUM_DRIVER, 'llvmpipe');
  assert.match(result.stderr, /Retrying once with software rendering/);
}

// 5. Persistent GPU failure retries at most once and preserves exit code
{
  const { result, calls } = await runCase('gpu-fallback-bounded', {
    mockScript: `${recordCall}
process.stderr.write('NoSupportedDeviceFound\\n');
process.exit(42);`,
  });
  assert.equal(result.status, 42);
  assert.equal(calls.length, 2);
  assert.equal(calls[0].env.LIBGL_ALWAYS_SOFTWARE, null);
  assert.equal(calls[1].env.LIBGL_ALWAYS_SOFTWARE, '1');
}

// 6. Generic X11 failure or unrelated error does NOT retry and preserves exit code
{
  const { result, calls } = await runCase('x11-error-no-retry', {
    mockScript: `${recordCall}
process.stderr.write('Failed to initialize X11 client: connection refused\\n');
process.exit(17);`,
  });
  assert.equal(result.status, 17);
  assert.equal(calls.length, 1);
}

// 7. Crash after window/session opened does NOT retry even with GPU error text
{
  const { result, calls } = await runCase('post-open-no-retry', {
    mockScript: `${recordCall}
if (process.env.DESEGNOS_LAUNCHER_READY_FILE) {
  fs.writeFileSync(process.env.DESEGNOS_LAUNCHER_READY_FILE, 'ready\\n');
}
process.stderr.write('Unable to init GPU context\\n');
process.exit(19);`,
  });
  assert.equal(result.status, 19);
  assert.equal(calls.length, 1);
}

// 8. Headless --gpui-backend bypasses display/rendering env mutation
{
  const { result, calls } = await runCase('headless-backend', {
    args: ['--gpui-backend'],
    env: { GDK_BACKEND: 'custom-sentinel' },
    mockScript: `${recordCall} process.exit(0);`,
  });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0].args, ['--gpui-backend']);
  assert.equal(calls[0].env.GDK_BACKEND, 'custom-sentinel');
  assert.equal(calls[0].env.LIBGL_ALWAYS_SOFTWARE, null);
}

// 9-12. SIGTERM and SIGINT sent to launcher PID alone (before and after readiness)
// must forward termination, reap the supervised child, and never trigger software fallback.
async function runSignalCase(signalName, afterReady) {
  const dir = await mkdtemp(join(tmpdir(), `desegnos-launcher-${signalName}-${afterReady ? 'post' : 'pre'}-`));
  try {
    const launcher = join(dir, 'desegnos');
    const mockEditor = join(dir, 'desegnos-gpui');
    const logFile = join(dir, 'invocations.jsonl');
    const startedFile = join(dir, 'child.pid');
    const receivedFile = join(dir, 'received.sig');
    await copyFile(launcherSource, launcher);
    await chmod(launcher, 0o755);
    await writeFile(
      mockEditor,
      `#!/usr/bin/env node
${recordCall}
for (const sig of ['SIGTERM', 'SIGINT']) {
  process.on(sig, () => {
    fs.writeFileSync(${JSON.stringify(receivedFile)}, sig);
    setTimeout(() => process.exit(sig === 'SIGINT' ? 130 : 143), 50);
  });
}
if (${afterReady} && process.env.DESEGNOS_LAUNCHER_READY_FILE) {
  fs.writeFileSync(process.env.DESEGNOS_LAUNCHER_READY_FILE, 'ready\\n');
}
if (!${afterReady}) {
  // Even if GPU-like text appeared before cancellation, cancellation must never trigger fallback.
  process.stderr.write('Unable to init GPU context\\n');
}
fs.writeFileSync(${JSON.stringify(startedFile)}, String(process.pid));
setInterval(() => {}, 1000);
`,
    );
    await chmod(mockEditor, 0o755);

    const child = spawn(launcher, [], {
      env: cleanEnv({ MOCK_LOG_FILE: logFile }),
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let stderr = '';
    child.stderr.on('data', chunk => { stderr += chunk.toString(); });

    const deadline = Date.now() + 5000;
    while (!existsSync(startedFile) && Date.now() < deadline) await delay(25);
    assert.ok(existsSync(startedFile), `${signalName} (${afterReady ? 'post' : 'pre'}): mock editor never started`);
    const editorPid = Number((await readFile(startedFile, 'utf8')).trim());
    if (afterReady) {
      await delay(80);
    }

    // Signal the launcher PID alone.
    process.kill(child.pid, signalName);

    const exit = await Promise.race([
      new Promise((resolveExit, rejectExit) => {
        child.once('error', rejectExit);
        child.once('exit', (code, sig) => resolveExit({ code, sig }));
      }),
      delay(5000).then(() => {
        child.kill('SIGKILL');
        try { process.kill(editorPid, 'SIGKILL'); } catch {}
        throw new Error(`${signalName} (${afterReady ? 'post' : 'pre'}): launcher did not exit after signal`);
      }),
    ]);

    assert.notEqual(exit.code, 0, `${signalName}: expected non-zero exit`);
    assert.equal(existsSync(`/proc/${editorPid}`), false, `${signalName}: supervised editor child ${editorPid} was left running!`);
    assert.equal(
      (await readFile(receivedFile, 'utf8')).trim(),
      signalName,
      `${signalName}: child did not receive forwarded signal`,
    );
    const calls = (await readFile(logFile, 'utf8')).trim().split('\n').map(line => JSON.parse(line));
    assert.equal(calls.length, 1, `${signalName}: cancellation must not trigger software fallback`);
    assert.doesNotMatch(stderr, /Retrying once with software rendering/);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

for (const sig of ['SIGTERM', 'SIGINT']) {
  await runSignalCase(sig, false);
  await runSignalCase(sig, true);
}

console.log(`PASS: Linux launcher hardware-first, fallback, and signal checks (${launcherSource})`);
