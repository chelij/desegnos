import { stat } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { toolchainEnvironment } from './toolchain.mjs';
import { runCommand } from './run.mjs';
import { cefWorkerExecutable } from './prepare-cef.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));

export const localProfile = { CARGO_PROFILE_RELEASE_LTO: 'false', CARGO_PROFILE_RELEASE_CODEGEN_UNITS: '16', CARGO_PROFILE_RELEASE_INCREMENTAL: 'true' };

export async function buildRelease({ run = (program, args, options) => runCommand(program, args, { ...options, cwd: root }), inspect = stat, env = toolchainEnvironment(), platform = process.platform, dist = false } = {}) {
  const buildEnv = dist ? env : { ...env, ...localProfile };
  await run(process.execPath, [join(root, 'scripts/prepare-gpui-bundle.mjs')], { env: buildEnv });
  await run(process.execPath, [join(root, 'scripts/run.mjs'), 'tauri', 'build', '--no-bundle', '--features', 'custom-protocol', '--config', join(root, 'target/gpui-sidecar/tauri.gpui.conf.json')], { env: buildEnv });
  const metadata = JSON.parse(await run('cargo', ['metadata', '--offline', '--no-deps', '--format-version', '1'], { env, capture: true }));
  const target = env.CARGO_BUILD_TARGET;
  const targetPlatform = target ? (target.includes('windows') ? 'win32' : target.includes('darwin') ? 'darwin' : 'linux') : platform;
  const windows = targetPlatform === 'win32';
  const binary = join(metadata.target_directory, ...(target ? [target] : []), 'release', windows ? 'desegnos.exe' : 'desegnos');
  const editor = join(metadata.target_directory, ...(target ? [target] : []), 'release', windows ? 'desegnos-gpui.exe' : 'desegnos-gpui');
  const cefWorker = join(metadata.target_directory, ...(target ? [target] : []), 'release', 'cef', cefWorkerExecutable(targetPlatform));
  await inspect(editor);
  await inspect(cefWorker);
  const information = await inspect(binary);
  console.log(`${binary}: ${information.size} bytes; modified ${information.mtime.toISOString()}`);
  console.log(`CEF runtime: ${cefWorker}`);
  if (platform === 'linux' && (!target || target.includes('linux'))) {
    await run(process.execPath, [join(root, 'tests/native/gpui-editor.mjs'), '--osr'], { env: {...env, GPUI_EDITOR_BINARY:binary, GPUI_EDITOR_WRAPPER:'1', DESEGNOS_NATIVE_BINARY:binary} });
  } else console.log('Skipping guarded Xvfb startup check: it requires a Linux host and Linux executable.');
}

const entry = process.argv[1] && resolve(process.argv[1]);
const script = fileURLToPath(import.meta.url);
if (entry && (process.platform === 'win32' ? entry.toLowerCase() === script.toLowerCase() : entry === script)) {
  try { await buildRelease({ dist: process.argv.includes('--dist') }); }
  catch (error) { console.error(`Desegnos release: ${error.message}`); process.exitCode = 1; }
}
