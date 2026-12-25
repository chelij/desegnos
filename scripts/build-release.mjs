import { stat } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { toolchainEnvironment } from './toolchain.mjs';
import { runCommand } from './run.mjs';
import { cefWorkerExecutable, prepareCef } from './prepare-cef.mjs';
import { packageRelease, resolveTargetInfo } from './package-release.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));

export const localProfile = {
  CARGO_PROFILE_RELEASE_LTO: 'false',
  CARGO_PROFILE_RELEASE_CODEGEN_UNITS: '16',
  CARGO_PROFILE_RELEASE_INCREMENTAL: 'true',
};

export async function buildRelease({
  run = (program, args, options) => runCommand(program, args, { ...options, cwd: options?.cwd ?? root }),
  inspect = stat,
  prepareCefFn = prepareCef,
  packageFn = packageRelease,
  env = toolchainEnvironment(),
  platform = process.platform,
  arch = process.arch,
  dist = false,
  bundle = true,
} = {}) {
  const buildEnv = dist ? env : { ...env, ...localProfile };
  const target = env.CARGO_BUILD_TARGET;
  const { targetPlatform, targetArch } = resolveTargetInfo(target, platform, arch);
  const metadata = JSON.parse(await run('cargo', ['metadata', '--offline', '--no-deps', '--format-version', '1'], { env, capture: true }));
  const output = join(metadata.target_directory, ...(target ? [target] : []), 'release');
  const windows = targetPlatform === 'win32';
  const binary = join(output, windows ? 'desegnos.exe' : 'desegnos');
  const editor = join(output, windows ? 'desegnos-gpui.exe' : 'desegnos-gpui');
  const cefDir = join(output, 'cef');
  const cefWorker = join(cefDir, cefWorkerExecutable(targetPlatform));

  await prepareCefFn({
    destination: cefDir,
    required: true,
    env: buildEnv,
    platform: targetPlatform,
    arch: targetArch === 'aarch64' ? 'arm64' : 'x64',
  });
  await run('cargo', ['build', '--locked', '-p', 'desegnos-ui', '-p', 'desegnos-desktop', '--release', ...(target ? ['--target', target] : [])], { env: buildEnv });

  await inspect(editor);
  await inspect(cefWorker);
  const information = await inspect(binary);
  console.log(`${binary}: ${information.size} bytes; modified ${information.mtime.toISOString()}`);
  console.log(`CEF runtime: ${cefWorker}`);

  let artifacts = [];
  if (bundle && targetPlatform === platform) {
    const packaged = await packageFn({
      target,
      allFormats: false,
      sign: false,
      skipBuild: true,
      env: buildEnv,
      platform,
      arch,
      run,
      prepareCefFn,
    });
    artifacts = packaged.artifacts;
    for (const artifact of artifacts) {
      const info = await inspect(artifact);
      console.log(`Package: ${artifact} (${info.size} bytes)`);
    }
  }

  if (platform === 'linux' && targetPlatform === 'linux') {
    await run(process.execPath, [join(root, 'tests/native/linux-launcher.mjs')], {
      env: { ...env, DESEGNOS_LAUNCHER_BINARY: binary },
    });
  } else {
    console.log('Skipping Linux launcher verification: it requires a Linux host and Linux executable.');
  }
  return { binary, editor, cefWorker, artifacts };
}

const entry = process.argv[1] && resolve(process.argv[1]);
const script = fileURLToPath(import.meta.url);
if (entry && (process.platform === 'win32' ? entry.toLowerCase() === script.toLowerCase() : entry === script)) {
  try { await buildRelease({ dist: process.argv.includes('--dist') }); }
  catch (error) { console.error(`Desegnos release: ${error.message}`); process.exitCode = 1; }
}
