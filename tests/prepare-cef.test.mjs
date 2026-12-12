import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { cefBundleConfig, cefPlatform, cefVersion, prepareCef } from '../scripts/prepare-cef.mjs';

test('maps supported desktop targets to pinned binary distributions', () => {
  assert.equal(cefPlatform('linux', 'x64').distribution, 'linux64');
  assert.equal(cefPlatform('linux', 'arm64').distribution, 'linuxarm64');
  assert.equal(cefPlatform('darwin', 'arm64').distribution, 'macosarm64');
  assert.equal(cefPlatform('darwin', 'arm64', 'x86_64-apple-darwin').distribution, 'macosx64');
  assert.equal(cefPlatform('win32', 'x64').executable, 'desegnos-cef-worker.exe');
  assert.equal(cefPlatform('win32', 'arm64').distribution, 'windowsarm64');
  assert.throws(() => cefPlatform('linux', 'x64', 'x86_64-pc-windows-msvc'), /Unsupported CEF build/);
});

test('maps staged runtime into relocatable Tauri installer resources', () => {
  const runtime = join('target folder', 'release', 'cef');
  assert.deepEqual(cefBundleConfig(runtime, 'x86_64-unknown-linux-gnu'), { resources: { [runtime]: 'cef/' } });
  const windows = cefBundleConfig(runtime, 'x86_64-pc-windows-msvc');
  assert.deepEqual(windows.resources, { [runtime]: 'cef/' });
  assert.ok(windows.windows.nsis.installerHooks.endsWith(join('windows', 'cef-runtime.nsh')));
  assert.deepEqual(cefBundleConfig(runtime, 'aarch64-apple-darwin'), {
    macOS: { minimumSystemVersion: '13.0', files: { 'Frameworks/desegnos-cef-worker.app': join(runtime, 'desegnos-cef-worker.app') } },
  });
});

test('offline editor builds skip missing SDK; release cannot silently omit it', async t => {
  const cache = await mkdtemp(join(tmpdir(), 'desegnos-cef-test-'));
  t.after(() => rm(cache, { recursive: true, force: true }));
  const options = { platform: 'linux', arch: 'x64', env: { DESEGNOS_CEF_CACHE: cache },
    run: () => assert.fail('missing SDK must not run any build commands') };
  assert.equal(await prepareCef(options), undefined);
  await assert.rejects(prepareCef({ ...options, required: true }), /CEF SDK missing/);
  await assert.rejects(prepareCef({ ...options, fetchSdk: true,
    download: async (url, output) => {
      assert.match(url, /linux64_minimal\.tar\.xz$/);
      await writeFile(output, 'tampered payload');
    } }), /checksum mismatch/);
});

test('stages offline SDK using CMake without downloading and verifies worker entry point', async t => {
  const fixtures = await mkdtemp(join(tmpdir(), 'desegnos-cef-test-'));
  t.after(() => rm(fixtures, { recursive: true, force: true }));
  const sdk = join(fixtures, 'SDK with spaces');
  const destination = join(fixtures, 'bin', 'cef');
  await mkdir(join(sdk, 'include'), { recursive: true });
  await mkdir(join(sdk, 'cmake'));
  await writeFile(join(sdk, 'include', 'cef_app.h'), '');
  await writeFile(join(sdk, 'cmake', 'FindCEF.cmake'), '');
  await writeFile(join(sdk, 'include', 'cef_version.h'), `#define CEF_VERSION "${cefVersion}"\n`);
  const commands = [];
  const expected = join(destination, 'desegnos-cef-worker.app', 'Contents', 'MacOS', 'desegnos-cef-worker');
  const worker = await prepareCef({ destination, required: true, platform: 'darwin', arch: 'arm64',
    env: { DESEGNOS_CEF_CACHE: fixtures, DESEGNOS_CEF_SDK: sdk, CARGO_BUILD_TARGET: 'x86_64-apple-darwin' },
    download: () => assert.fail('local CEF SDK must not download anything'),
    run: async (program, args) => {
      assert.equal(program, 'cmake');
      commands.push(args);
      if (args[0] === '--install') {
        await mkdir(join(destination, 'desegnos-cef-worker.app', 'Contents', 'MacOS'), { recursive: true });
        await writeFile(expected, '');
      }
    },
  });
  assert.deepEqual(commands.map(args => args[0]), ['-S', '--build', '--install']);
  assert.ok(commands[0].includes(`-DCEF_ROOT=${sdk}`));
  assert.ok(commands[0].includes('-DPROJECT_ARCH=x86_64'));
  assert.equal(worker, expected);
});
