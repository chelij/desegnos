import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdir, mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { cefBundleConfig, cefPlatform, cefVersion, prepareCef } from '../scripts/prepare-cef.mjs';
import { verifyMacCefRuntime } from '../scripts/verify-cef-macos.mjs';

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
  const linux = cefBundleConfig(runtime, 'x86_64-unknown-linux-gnu');
  assert.deepEqual(linux.resources, { [runtime]: 'cef/' });
  assert.ok(linux.linux.deb.depends.includes('libnss3') && linux.linux.deb.depends.includes('libgbm1'));
  assert.ok(linux.linux.rpm.depends.includes('nss') && linux.linux.rpm.depends.includes('mesa-libgbm'));
  const windows = cefBundleConfig(runtime, 'x86_64-pc-windows-msvc');
  assert.deepEqual(windows.resources, { [runtime]: 'cef/' });
  assert.ok(windows.windows.nsis.installerHooks.endsWith(join('windows', 'cef-runtime.nsh')));
  assert.ok(windows.windows.wix.fragmentPaths[0].endsWith(join('windows', 'cef-runtime.wxs')));
  assert.deepEqual(windows.windows.wix.componentRefs, ['DesegnosCefRuntimeAcl']);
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

async function macWorkerFixture(app) {
  const write = async (file, mode) => {
    await mkdir(join(file, '..'), { recursive: true });
    await writeFile(file, 'local fixture', { mode });
  };
  const framework = join(app, 'Contents', 'Frameworks', 'Chromium Embedded Framework.framework');
  const version = join(framework, 'Versions', 'A');
  await write(join(app, 'Contents', 'MacOS', 'desegnos-cef-worker'), 0o755);
  await write(join(app, 'Contents', 'Info.plist'));
  await write(join(version, 'Chromium Embedded Framework'));
  await write(join(version, 'Resources', 'Info.plist'));
  await write(join(version, 'Resources', 'icudtl.dat'));
  await write(join(version, 'Resources', 'resources.pak'));
  await write(join(version, 'Resources', 'en.lproj', 'locale.pak'));
  await write(join(version, 'Libraries', 'libcef_sandbox.dylib'));
  for (const name of ['Chromium Embedded Framework', 'Libraries', 'Resources']) {
    await symlink(`Versions/A/${name}`, join(framework, name));
  }
  await symlink('A', join(framework, 'Versions', 'Current'));
  for (const role of ['', ' (Alerts)', ' (GPU)', ' (Plugin)', ' (Renderer)']) {
    const name = `desegnos-cef-worker Helper${role}`;
    const contents = join(app, 'Contents', 'Frameworks', `${name}.app`, 'Contents');
    await write(join(contents, 'Info.plist'));
    await write(join(contents, 'MacOS', name), 0o755);
  }
  return framework;
}

test('stages offline SDK using CMake and checks nested framework/helper architecture', { skip: process.platform === 'win32' }, async t => {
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
      commands.push([program, ...args]);
      if (args[0] === '--install') await macWorkerFixture(join(destination, 'desegnos-cef-worker.app'));
    },
  });
  assert.deepEqual(commands.slice(0, 3).map(args => args.slice(0, 2)), [
    ['cmake', '-S'], ['cmake', '--build'], ['cmake', '--install'],
  ]);
  assert.ok(commands[0].includes(`-DCEF_ROOT=${sdk}`));
  assert.ok(commands[0].includes('-DPROJECT_ARCH=x86_64'));
  assert.equal(worker, expected);
  const archChecks = commands.slice(3);
  assert.equal(archChecks.length, 8);
  assert.ok(archChecks.every(([program, , mode, arch]) => program === 'lipo' && mode === '-verify_arch' && arch === 'x86_64'));
  assert.ok(archChecks.some(([, path]) => path.endsWith('libcef_sandbox.dylib')));
  assert.ok(archChecks.some(([, path]) => path.endsWith('desegnos-cef-worker Helper (Renderer)')));
});


test('Mac preflight rejects flattened framework links and missing CEF helpers', { skip: process.platform === 'win32' }, async t => {
  const folder = await mkdtemp(join(tmpdir(), 'desegnos-cef-macos-'));
  t.after(() => rm(folder, { recursive: true, force: true }));
  const app = join(folder, 'desegnos-cef-worker.app');
  const framework = await macWorkerFixture(app);
  await verifyMacCefRuntime(app);
  const renderer = 'desegnos-cef-worker Helper (Renderer)';
  const rendererFile = join(app, 'Contents', 'Frameworks', `${renderer}.app`, 'Contents', 'MacOS', renderer);
  await rm(rendererFile);
  await assert.rejects(verifyMacCefRuntime(app), /Missing CEF runtime file:.*Helper \(Renderer\)/);
  await rm(join(framework, 'Versions', 'Current'));
  await symlink(join(framework, 'Versions', 'A'), join(framework, 'Versions', 'Current'));
  await assert.rejects(verifyMacCefRuntime(app), /requires relative symlink Versions\/Current/);
});

test('both Windows installer paths configure only the same low-privilege read/execute grant', async () => {
  const windows = cefBundleConfig('runtime', 'x86_64-pc-windows-msvc').windows;
  const [msi, nsis] = await Promise.all([
    readFile(windows.wix.fragmentPaths[0], 'utf8'),
    readFile(windows.nsis.installerHooks, 'utf8'),
  ]);
  const grant = '*S-1-15-2-2:(OI)(CI)(RX)';
  assert.ok(msi.includes(grant) && nsis.includes(grant));
  assert.ok(msi.includes(`<Component Id="${windows.wix.componentRefs[0]}"`));
  assert.match(msi, /ExeCommand="&quot;\[SystemFolder\]icacls\.exe&quot;/);
  assert.match(msi, /Execute="deferred" Impersonate="no" Return="check"/);
  assert.match(msi, /After="InstallFiles">NOT \(REMOVE~="ALL"\)/);
});
