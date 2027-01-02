import assert from 'node:assert/strict';
import { chmod, copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import test from 'node:test';
import { buildRelease, localProfile } from '../scripts/build-release.mjs';
import { packageRelease } from '../scripts/package-release.mjs';
import { cefWorkerExecutable } from '../scripts/prepare-cef.mjs';
import { decodeSigningKey, encodeUpdaterSignature, signArtifact } from '../scripts/sign-release.mjs';
import { updaterManifest } from '../scripts/updater-manifest.mjs';

for (const [platform, target, executable, launcherCheck] of [
  ['win32', undefined, 'desegnos.exe', false],
  ['darwin', undefined, 'desegnos', false],
  ['linux', undefined, 'desegnos', true],
  ['linux', 'x86_64-pc-windows-msvc', 'desegnos.exe', false],
]) {
  test(`local release on ${platform}, target ${target ?? 'host'} builds once without Tauri`, async () => {
    const calls = [], inspected = [], cefCalls = [], packageCalls = [];
    const env = target ? { CARGO_BUILD_TARGET: target } : {};
    const run = async (program, args, options) => {
      calls.push({ program, args, options });
      return JSON.stringify({ target_directory: join('custom target', 'directory') });
    };
    const prepareCefFn = async opts => { cefCalls.push(opts); };
    const packageFn = async opts => {
      packageCalls.push(opts);
      return { artifacts: [join('custom target', 'directory', 'release', 'bundle', 'Desegnos_0.2.2_amd64.deb')] };
    };
    await buildRelease({
      platform, env, run, prepareCefFn, packageFn,
      inspect: async path => {
        inspected.push(path);
        return { size: 123, mtime: new Date(0) };
      },
    });
    assert.equal(cefCalls.length, 1);
    assert.equal(calls[0].program, 'cargo');
    assert.deepEqual(calls[0].args, ['metadata', '--offline', '--no-deps', '--format-version', '1']);
    assert.equal(calls[1].program, 'cargo');
    assert.deepEqual(
      calls[1].args,
      ['build', '--locked', '-p', 'desegnos-ui', '-p', 'desegnos-desktop', '--release', ...(target ? ['--target', target] : [])],
    );
    const output = join('custom target', 'directory', ...(target ? [target] : []), 'release');
    const binary = join(output, executable);
    assert.deepEqual(inspected.slice(0, 3), [
      join(output, executable.replace('desegnos', 'desegnos-gpui')),
      join(output, 'cef', cefWorkerExecutable(target?.includes('windows') ? 'win32' : platform)),
      binary,
    ]);
    assert.equal(packageCalls.length, target ? 0 : 1);
    if (packageCalls.length) assert.equal(packageCalls[0].skipBuild, true);
    assert.equal(calls.length, launcherCheck ? 3 : 2);
    if (launcherCheck) {
      assert.match(calls[2].args[0], /linux-launcher\.mjs$/);
      assert.equal(calls[2].options.env.DESEGNOS_LAUNCHER_BINARY, binary);
    }
    assert.deepEqual(calls[1].options.env, { ...env, ...localProfile });
    assert.equal(calls[0].options.env, env);
  });
}

test('a distribution build keeps the full release profile', async () => {
  const calls = [], env = {};
  await buildRelease({
    platform: 'darwin', env, dist: true, bundle: false,
    prepareCefFn: async () => {},
    inspect: async () => ({ size: 1, mtime: new Date(0) }),
    run: async (_program, _args, options) => { calls.push(options.env); return JSON.stringify({ target_directory: 'target' }); },
  });
  for (const used of calls) assert.equal(used, env);
});

test('a failed release build stops before inspecting or launching an executable', async () => {
  let calls = 0;
  await assert.rejects(buildRelease({
    env: {},
    prepareCefFn: async () => {},
    run: async (_program, args) => {
      calls++;
      if (args[0] === 'metadata') return JSON.stringify({ target_directory: 'target' });
      throw new Error('build failed');
    },
    inspect: async () => assert.fail('must not inspect a stale binary'),
  }), /build failed/);
  assert.equal(calls, 2);
});

test('a missing installed CEF worker prevents packaging and launcher verification', async () => {
  const calls = [];
  await assert.rejects(buildRelease({
    platform: 'linux', env: {},
    prepareCefFn: async () => {},
    packageFn: async () => assert.fail('must not package without CEF worker'),
    run: async (_program, args) => { calls.push(args); return JSON.stringify({ target_directory: 'target' }); },
    inspect: async path => {
      if (path.endsWith(join('cef', 'desegnos-cef-worker'))) throw new Error('CEF worker not staged');
      return { size: 1, mtime: new Date(0) };
    },
  }), /CEF worker not staged/);
  assert.equal(calls.length, 2);
});

test('minisign signing preserves base64 .sig format and updater-manifest contract', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'desegnos-sign-test-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const artifact = join(dir, 'Desegnos_0.3.0_amd64.deb');
  await writeFile(artifact, 'deb-bytes');
  const rawKey = 'untrusted comment: minisign encrypted secret key\nRWRTESTKEY\n';
  const b64Key = Buffer.from(rawKey, 'utf8').toString('base64');
  assert.equal(decodeSigningKey(b64Key), rawKey);
  const minisig = 'untrusted comment: signature from minisign secret key\nRWQTESTSIG\n';
  const sigPath = await signArtifact(artifact, {
    env: { TAURI_SIGNING_PRIVATE_KEY: b64Key, TAURI_SIGNING_PRIVATE_KEY_PASSWORD: 'pw' },
    runner: async (args, { input }) => {
      assert.equal(input, 'pw\n');
      const outIdx = args.indexOf('-x');
      await writeFile(args[outIdx + 1], minisig, 'utf8');
    },
  });
  assert.equal(sigPath, `${artifact}.sig`);
  const encoded = (await readFile(sigPath, 'utf8')).trim();
  assert.equal(encoded, encodeUpdaterSignature(minisig));
  assert.equal(Buffer.from(encoded, 'base64').toString('utf8'), minisig);

  const manifest = updaterManifest({
    'Desegnos_0.3.0_amd64.AppImage.sig': encoded,
    'Desegnos_0.3.0_amd64.deb.sig': encoded,
    'Desegnos-0.3.0-1.x86_64.rpm.sig': encoded,
    'Desegnos_x64.app.tar.gz.sig': encoded,
    'Desegnos_aarch64.app.tar.gz.sig': encoded,
    'Desegnos_0.3.0_x64_en-US.msi.sig': encoded,
    'Desegnos_0.3.0_x64-setup.exe.sig': encoded,
  }, 'chelij/desegnos', 'v0.3.0', new Date('2026-12-20T00:00:00Z'));
  assert.equal(manifest.version, '0.3.0');
  assert.equal(manifest.platforms['linux-x86_64-deb'].signature, encoded);
  assert.match(manifest.platforms['linux-x86_64-deb'].url, /Desegnos_0\.3\.0_amd64\.deb$/);
});

test('run.mjs forwards arguments and exit codes without Tauri CLI', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'desegnos-run-test-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await mkdir(join(dir, 'scripts'));
  await copyFile(new URL('../scripts/run.mjs', import.meta.url), join(dir, 'scripts/run.mjs'));
  await writeFile(join(dir, 'scripts/toolchain.mjs'), 'export const toolchainEnvironment = () => ({ ...process.env });\n');
  const forwarded = spawnSync(process.execPath, [
    'scripts/run.mjs', process.execPath, '-e',
    'console.log(JSON.stringify(process.argv.slice(1))); process.exit(17);', 'argument with spaces',
  ], { cwd: dir, encoding: 'utf8' });
  assert.ifError(forwarded.error);
  assert.equal(forwarded.status, 17, forwarded.stderr);
  assert.deepEqual(JSON.parse(forwarded.stdout), ['argument with spaces']);
});

test('packageRelease --artifacts-out writes only artifact and signature paths, separate from build logs', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'desegnos-pkg-list-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const releaseDir = join(dir, 'target', 'release');
  const cefDir = join(releaseDir, 'cef');
  await mkdir(cefDir, { recursive: true });
  await writeFile(join(releaseDir, 'desegnos'), '#!/bin/sh\n', { mode: 0o755 });
  await writeFile(join(releaseDir, 'desegnos-gpui'), '#!/bin/sh\n', { mode: 0o755 });
  await writeFile(join(cefDir, 'desegnos-cef-worker'), '#!/bin/sh\n', { mode: 0o755 });
  const listFile = join(dir, 'artifacts.txt');

  const result = await packageRelease({
    platform: 'linux',
    arch: 'x64',
    formats: ['deb'],
    sign: true,
    artifactsOut: listFile,
    env: {},
    prepareCefFn: async () => { console.log('noisy cmake log line'); },
    run: async (program, args) => {
      if (program === 'cargo' && args[0] === 'metadata') {
        return JSON.stringify({ target_directory: join(dir, 'target') });
      }
      if (program === 'ar') {
        await writeFile(args[1], 'fake-deb');
      }
      console.log(`noisy ${program} log line`);
      return '';
    },
    signFn: async artifactPath => {
      const sig = `${artifactPath}.sig`;
      await writeFile(sig, 'c2ln\n');
      return sig;
    },
  });

  const lines = (await readFile(listFile, 'utf8')).trim().split('\n');
  assert.equal(lines.length, 2);
  assert.match(lines[0], /Desegnos_.*_amd64\.deb$/);
  assert.equal(lines[1], `${lines[0]}.sig`);
  assert.deepEqual(lines, result.outputs);
});

test('DES-396 Windows NSIS and WiX MSI installers both register .desegnos file association', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'desegnos-win-assoc-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const releaseDir = join(dir, 'target', 'release');
  const cefDir = join(releaseDir, 'cef');
  await mkdir(cefDir, { recursive: true });
  await writeFile(join(releaseDir, 'desegnos.exe'), 'exe');
  await writeFile(join(releaseDir, 'desegnos-gpui.exe'), 'exe');
  await writeFile(join(cefDir, 'desegnos-cef-worker.exe'), 'exe');

  let capturedNsi = '';
  let capturedWxs = '';
  await packageRelease({
    platform: 'win32',
    arch: 'x64',
    skipBuild: true,
    sign: false,
    env: {},
    prepareCefFn: async () => {},
    run: async (program, args) => {
      if (program === 'cargo' && args[0] === 'metadata') {
        return JSON.stringify({ target_directory: join(dir, 'target') });
      }
      if (program === 'makensis') {
        capturedNsi = await readFile(args[0], 'utf8');
        const outMatch = capturedNsi.match(/^OutFile "(.+)"$/m);
        assert.ok(outMatch, 'NSIS script must declare OutFile');
        await writeFile(outMatch[1], 'fake-nsis-exe');
      }
      if (program === 'candle') {
        const wxsArg = args.find(a => a.endsWith('product.wxs'));
        assert.ok(wxsArg, 'candle must receive product.wxs');
        capturedWxs = await readFile(wxsArg, 'utf8');
      }
      if (program === 'light') {
        const outIdx = args.indexOf('-o');
        await writeFile(args[outIdx + 1], 'fake-msi');
      }
      return '';
    },
  });

  assert.match(capturedNsi, /WriteRegStr HKCR "\.desegnos" "" "Desegnos\.Project"/);
  assert.match(capturedNsi, /Desegnos\.Project\\shell\\open\\command/);
  assert.match(capturedWxs, /Component Id="DesegnosFileAssociation"/);
  assert.match(capturedWxs, /Key="\.desegnos" Value="Desegnos\.Project"/);
  assert.match(capturedWxs, /Key="Desegnos\.Project\\shell\\open\\command" Value="&quot;\[INSTALLDIR\]desegnos\.exe&quot; &quot;%1&quot;"/);
  assert.match(capturedWxs, /ComponentRef Id="DesegnosFileAssociation"/);
});
