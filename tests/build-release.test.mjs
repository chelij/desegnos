import assert from 'node:assert/strict';
import test from 'node:test';
import { join } from 'node:path';
import { buildRelease, localProfile } from '../scripts/build-release.mjs';
import { cefWorkerExecutable } from '../scripts/prepare-cef.mjs';

for (const [platform, target, executable, startup] of [
  ['win32', undefined, 'desegnos.exe', false],
  ['darwin', undefined, 'desegnos', false],
  ['linux', undefined, 'desegnos', true],
  ['linux', 'x86_64-pc-windows-msvc', 'desegnos.exe', false],
]) {
  test(`local release on ${platform}, target ${target ?? 'host'}`, async () => {
    const calls = [], inspected = [];
    const env = target ? { CARGO_BUILD_TARGET: target } : {};
    const run = async (program, args, options) => {
      calls.push({ program, args, options });
      return JSON.stringify({ target_directory: join('custom target', 'directory') });
    };
    await buildRelease({ platform, env, run, inspect: async path => {
      inspected.push(path); return { size: 123, mtime: new Date(0) };
    } });
    assert.equal(calls[0].program, process.execPath);
    assert.match(calls[0].args[0], /prepare-gpui-bundle\.mjs$/);
    assert.match(calls[1].args[0], /run\.mjs$/);
    assert.deepEqual(calls[1].args.slice(1,6), ['tauri', 'build', '--no-bundle', '--features', 'custom-protocol']);
    assert.equal(calls[1].args[6], '--config');
    assert.match(calls[1].args[7], /tauri\.gpui\.conf\.json$/);
    assert.equal(calls[2].program, 'cargo');
    assert.deepEqual(calls[2].args, ['metadata', '--offline', '--no-deps', '--format-version', '1']);
    const binary = join('custom target', 'directory', ...(target ? [target] : []), 'release', executable);
    const output = join('custom target', 'directory', ...(target ? [target] : []), 'release');
    assert.deepEqual(inspected, [
      join(output, executable.replace('desegnos','desegnos-gpui')),
      join(output, 'cef', cefWorkerExecutable(target?.includes('windows') ? 'win32' : platform)),
      binary,
    ]);
    assert.equal(calls.length, startup ? 4 : 3);
    if (startup) { assert.match(calls[3].args[0], /gpui-editor\.mjs$/); assert.equal(calls[3].options.env.DESEGNOS_NATIVE_BINARY, binary); }
    assert.deepEqual(calls[0].options.env, { ...env, ...localProfile });
    assert.deepEqual(calls[1].options.env, { ...env, ...localProfile });
    assert.equal(calls[2].options.env, env);
  });
}

test('a distribution build keeps the full release profile', async () => {
  const calls = [], env = {};
  await buildRelease({ platform: 'darwin', env, dist: true, inspect: async () => ({ size: 1, mtime: new Date(0) }),
    run: async (program, args, options) => { calls.push(options.env); return JSON.stringify({ target_directory: 'target' }); } });
  for (const used of calls) assert.equal(used, env);
});

test('a failed release build stops before inspecting or launching an executable', async () => {
  let calls = 0;
  await assert.rejects(buildRelease({ env: {}, run: async () => {
    calls++; throw new Error('build failed');
  }, inspect: async () => assert.fail('must not inspect a stale binary') }), /build failed/);
  assert.equal(calls, 1);
});

test('a missing installed CEF worker prevents the guarded release launch', async () => {
  const calls = [];
  await assert.rejects(buildRelease({ platform: 'linux', env: {},
    run: async (program, args) => { calls.push(args); return JSON.stringify({ target_directory: 'target' }); },
    inspect: async path => {
      if (path.endsWith(join('cef', 'desegnos-cef-worker'))) throw new Error('CEF worker not staged');
      return { size: 1, mtime: new Date(0) };
    } }), /CEF worker not staged/);
  assert.equal(calls.length, 3);
});
