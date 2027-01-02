import { createHash } from 'node:crypto';
import { createReadStream, createWriteStream } from 'node:fs';
import { mkdir, mkdtemp, readFile, rename, rm, stat, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { pipeline } from 'node:stream/promises';
import { fileURLToPath } from 'node:url';
import { runCommand } from './run.mjs';
import { toolchainEnvironment } from './toolchain.mjs';
import { verifyMacCefRuntime } from './verify-cef-macos.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
export const cefVersion = '156.0.34+g69a489b+chromium-156.0.8078.129';
const checksums = {
  linux64: '2ea87b60d94d0612bbbdcc6705f90008d92ec984',
  linuxarm64: '274275f5d80b9bda445efafc82b45371509f47f3',
  macosx64: '16601020841a212343a7f0f2d0ee7d9f4e3d6f07',
  macosarm64: '6403eee9228056869299b493835e4db73e30bcfa',
  windows64: 'e349d652bb2762df551f9b67535475ec89947841',
  windowsarm64: '4eb19f4fba2c04f42876bd41a3b33966d5577afa',
};

export function cefWorkerExecutable(platform) {
  return platform === 'darwin'
    ? join('desegnos-cef-worker.app', 'Contents', 'MacOS', 'desegnos-cef-worker')
    : 'desegnos-cef-worker' + (platform === 'win32' ? '.exe' : '');
}

export function cefBundleConfig(runtime, target) {
  if (target.includes('apple-darwin')) {
    const worker = 'desegnos-cef-worker.app';
    return { macOS: { minimumSystemVersion: '13.0', files: { [`Frameworks/${worker}`]: join(runtime, worker) } } };
  }
  const resources = { [runtime]: 'cef/' };
  return target.includes('windows')
    ? { resources, windows: {
      nsis: { installerHooks: join(root, 'crates', 'desegnos-desktop', 'windows', 'cef-runtime.nsh') },
      wix: {
        fragmentPaths: [join(root, 'crates', 'desegnos-desktop', 'windows', 'cef-runtime.wxs')],
        componentRefs: ['DesegnosCefRuntimeAcl'],
      },
    } }
    : {
      resources,
      linux: {
        deb: { depends: ['libasound2 | libasound2t64', 'libcups2 | libcups2t64', 'libgbm1',
          'libnspr4', 'libnss3', 'libudev1', 'libxcomposite1', 'libxdamage1', 'libxrandr2', 'libxkbcommon0'] },
        rpm: { depends: ['alsa-lib', 'cups-libs', 'mesa-libgbm', 'nspr', 'nss',
          'systemd-libs', 'libXcomposite', 'libXdamage', 'libXrandr', 'libxkbcommon'] },
      },
    };
}

export function cefPlatform(platform, arch, target) {
  const hostOS = { linux: 'linux', darwin: 'macos', win32: 'windows' }[platform];
  const hostArch = { x64: 'x86_64', arm64: 'arm64' }[arch];
  const targetOS = target ? ['linux', 'macos', 'windows'].find(os => target.includes(os === 'macos' ? 'darwin' : os)) : hostOS;
  const targetArch = target ? { x86_64: 'x86_64', aarch64: 'arm64' }[target.split('-')[0]] : hostArch;
  if (!hostOS || !targetArch || targetOS !== hostOS || (hostArch !== targetArch && hostOS !== 'macos')) {
    throw new Error(`Unsupported CEF build host/target: ${platform}/${arch} → ${target ?? 'host'}`);
  }
  return {
    distribution: targetOS + (targetArch === 'arm64' ? 'arm64' : targetOS === 'macos' ? 'x64' : '64'),
    arch: targetArch,
    executable: cefWorkerExecutable(platform),
  };
}

async function exists(path) {
  try { return (await stat(path)).isFile(); }
  catch (error) { if (error.code === 'ENOENT') return false; throw error; }
}

async function verifySdk(sdk) {
  if (!await exists(join(sdk, 'include', 'cef_app.h')) || !await exists(join(sdk, 'cmake', 'FindCEF.cmake'))) return false;
  if (!await exists(join(sdk, 'include', 'cef_version.h'))) return false;
  const version = await readFile(join(sdk, 'include', 'cef_version.h'), 'utf8');
  return version.match(/^#define CEF_VERSION "([^"]+)"/m)?.[1] === cefVersion;
}

async function provisionSdk({ cache, sdk, distribution, run, env, download }) {
  await mkdir(cache, { recursive: true });
  const staging = await mkdtemp(join(cache, '.download-'));
  const archiveName = `cef_binary_${cefVersion}_${distribution}_minimal.tar.xz`;
  const archive = join(staging, archiveName);
  const extracted = join(staging, 'sdk');
  try {
    if (download) {
      await download(`https://cef-builds.spotifycdn.com/${encodeURIComponent(archiveName)}`, archive);
    } else {
      console.log(`Downloading ${archiveName}`);
      const response = await fetch(`https://cef-builds.spotifycdn.com/${encodeURIComponent(archiveName)}`, { signal: AbortSignal.timeout(20 * 60 * 1000) });
      if (!response.ok || !response.body) throw new Error(`CEF SDK download failed: HTTP ${response.status}`);
      await pipeline(response.body, createWriteStream(archive, { flags: 'wx' }));
    }
    const sha1 = createHash('sha1');
    for await (const bytes of createReadStream(archive)) sha1.update(bytes);
    if (sha1.digest('hex') !== checksums[distribution]) throw new Error(`CEF SDK checksum mismatch: ${archiveName}`);
    await mkdir(extracted);
    await run('tar', ['-xf', archive, '--strip-components', '1', '-C', extracted], { env, cwd: root });
    if (!await verifySdk(extracted)) throw new Error('The CEF archive did not contain a complete SDK');
    try { await rename(extracted, sdk); }
    catch (error) { if (!['ENOTEMPTY', 'EEXIST', 'EPERM'].includes(error.code) || !await verifySdk(sdk)) throw error; }
  } finally {
    await rm(staging, { recursive: true, force: true });
  }
}

export async function prepareCef({
  destination, required = false, fetchSdk = false, env = toolchainEnvironment(),
  platform = process.platform, arch = process.arch, run = runCommand, download,
} = {}) {
  const cache = resolve(env.DESEGNOS_CEF_CACHE || join(root, '.tools', 'cef'));
  const triplet = cefPlatform(platform, arch, env.CARGO_BUILD_TARGET);
  const sdk = env.DESEGNOS_CEF_SDK ? resolve(env.DESEGNOS_CEF_SDK) : join(cache, `${cefVersion}-${triplet.distribution}`);
  if (!await verifySdk(sdk)) {
    if (env.DESEGNOS_CEF_SDK) throw new Error(`Expected CEF SDK ${cefVersion} at ${sdk}`);
    if (fetchSdk) await provisionSdk({ cache, sdk, distribution: triplet.distribution, run, env, download });
    else if (required) throw new Error('CEF SDK missing. Run npm run prepare:cef -- --fetch, or set DESEGNOS_CEF_SDK to an extracted SDK.');
    else return;
  }
  if (!destination) return sdk;
  const workerSource = join(root, 'native', 'cef-worker');
  const sdkKey = createHash('sha256').update(sdk).digest('hex').slice(0, 16);
  const configuration = 'Release';
  const generatorKey = createHash('sha256').update(env.CMAKE_GENERATOR || 'default').digest('hex').slice(0, 8);
  const build = join(cache, 'build', `${triplet.distribution}-${sdkKey}-${generatorKey}`);
  const visualStudio = platform === 'win32' && (!env.CMAKE_GENERATOR || env.CMAKE_GENERATOR.startsWith('Visual Studio'));
  const generatorArch = visualStudio ? ['-A', triplet.arch === 'arm64' ? 'ARM64' : 'x64'] : [];
  await run('cmake', ['-S', workerSource, '-B', build, ...generatorArch, `-DCEF_ROOT=${sdk}`, `-DPROJECT_ARCH=${triplet.arch}`, `-DCMAKE_BUILD_TYPE=${configuration}`], { env, cwd: root });
  await run('cmake', ['--build', build, '--config', configuration, '--parallel', '4'], { env, cwd: root });
  const stamp = join(destination, '.cef-sdk');
  const receipt = JSON.stringify([cefVersion, triplet.distribution, sdkKey]);
  const previous = await readFile(stamp, 'utf8').catch(error => {
    if (error.code === 'ENOENT') return;
    throw error;
  });
  if (previous && JSON.stringify(JSON.parse(previous).slice(0, 2)) !== JSON.stringify([cefVersion, triplet.distribution])) {
    throw new Error(`CEF runtime at ${destination} was built from a different SDK; move it aside before rebuilding.`);
  }
  await run('cmake', ['--install', build, '--config', configuration, '--prefix', destination], { env, cwd: root });
  if (!await exists(join(destination, triplet.executable))) throw new Error(`CEF worker missing after installation in ${destination}`);
  if (platform === 'darwin') {
    await verifyMacCefRuntime(join(destination, 'desegnos-cef-worker.app'), {
      arch: triplet.arch,
      run: (program, args) => run(program, args, { env, cwd: root }),
    });
  }
  await writeFile(stamp, receipt);
  return join(destination, triplet.executable);
}

const entry = process.argv[1] && resolve(process.argv[1]);
if (entry && (process.platform === 'win32' ? entry.toLowerCase() === fileURLToPath(import.meta.url).toLowerCase() : entry === fileURLToPath(import.meta.url))) {
  try {
    const arguments_ = process.argv.slice(2);
    let fetchSdk = false;
    let destination;
    for (let i = 0; i < arguments_.length; i++) {
      const argument = arguments_[i];
      if (argument === '--fetch') {
        fetchSdk = true;
      } else if (argument === '--dest') {
        const value = arguments_[++i];
        if (!value || value.startsWith('--')) throw new Error('Usage: npm run prepare:cef -- [--fetch] [--dest <dir>]');
        destination = resolve(value);
      } else {
        throw new Error('Usage: npm run prepare:cef -- [--fetch] [--dest <dir>]');
      }
    }
    const output = await prepareCef({ required: true, fetchSdk, destination });
    console.log(`${destination ? 'CEF worker' : 'CEF SDK'}: ${output}`);
  } catch (error) {
    console.error(`Desegnos CEF: ${error.message}`);
    process.exitCode = error.exitCode ?? 1;
  }
}
