// Validate CEF's versioned framework layout both before bundling and after
// moving/extracting the final Mac application. This never modifies signatures.
import { lstat, readlink, readdir, realpath, stat } from 'node:fs/promises';
import { isAbsolute, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { runCommand } from './run.mjs';

export const workerName = 'desegnos-cef-worker';
const frameworkName = 'Chromium Embedded Framework';
const helperRoles = ['', ' (Alerts)', ' (GPU)', ' (Plugin)', ' (Renderer)'];

async function requireFile(path, executable = false) {
  const file = await stat(path).catch(error => {
    if (error.code === 'ENOENT') throw Error(`Missing CEF runtime file: ${path}`);
    throw error;
  });
  if (!file.isFile() || (executable && !(file.mode & 0o111))) {
    throw Error(`Invalid CEF runtime ${executable ? 'executable' : 'file'}: ${path}`);
  }
}

export async function verifyMacCefRuntime(workerApp, { arch, signed = false, run = runCommand } = {}) {
  const root = await realpath(workerApp);
  const contents = join(root, 'Contents');
  const frameworks = join(contents, 'Frameworks');
  const framework = join(frameworks, `${frameworkName}.framework`);
  // These exact relative links are created by COPY_MAC_FRAMEWORK in the
  // pinned CEF SDK. Regular copies and absolute links may load at staging
  // time but do not make a relocatable, sealable versioned framework.
  const expectedLinks = [
    [frameworkName, `Versions/A/${frameworkName}`],
    ['Libraries', 'Versions/A/Libraries'],
    ['Resources', 'Versions/A/Resources'],
    ['Versions/Current', 'A'],
  ];
  for (const [name, target] of expectedLinks) {
    const link = join(framework, name);
    const actual = await lstat(link).then(info => info.isSymbolicLink() && readlink(link))
      .catch(error => { if (error.code === 'ENOENT') return false; throw error; });
    if (!actual || isAbsolute(actual) || actual !== target) {
      throw Error(`CEF framework requires relative symlink ${name} → ${target}`);
    }
    const path = relative(root, await realpath(link));
    if (path === '..' || path.startsWith(`..${sep}`) || isAbsolute(path)) {
      throw Error(`CEF framework symlink escapes the worker bundle: ${name}`);
    }
  }

  const browser = join(contents, 'MacOS', workerName);
  const library = join(framework, frameworkName);
  const sandbox = join(framework, 'Libraries', 'libcef_sandbox.dylib');
  const machO = [browser, library, sandbox];
  await requireFile(join(contents, 'Info.plist'));
  await requireFile(join(framework, 'Resources', 'Info.plist'));
  await requireFile(join(framework, 'Resources', 'icudtl.dat'));
  const entries = await readdir(join(framework, 'Resources'));
  if (!entries.some(name => name.endsWith('.pak')) || !entries.some(name => name.endsWith('.lproj'))) {
    throw Error('CEF framework resources are missing locale directories or resource packs');
  }
  for (const role of helperRoles) {
    const helper = `${workerName} Helper${role}`;
    const bundle = join(frameworks, `${helper}.app`, 'Contents');
    await requireFile(join(bundle, 'Info.plist'));
    machO.push(join(bundle, 'MacOS', helper));
  }
  for (const path of machO) {
    await requireFile(path, path !== library && path !== sandbox);
    if (arch) await run('lipo', [path, '-verify_arch', arch]);
  }
  if (signed) await run('codesign', ['--verify', '--deep', '--strict', workerApp]);
}

const entry = process.argv[1] && resolve(process.argv[1]);
if (entry === fileURLToPath(import.meta.url)) {
  try {
    const [bundle, arch, signed] = process.argv.slice(2);
    if (!bundle || !['x86_64', 'arm64'].includes(arch) || (signed && signed !== '--signed')) {
      throw Error('Usage: node scripts/verify-cef-macos.mjs <Desegnos.app> <x86_64|arm64> [--signed]');
    }
    const app = resolve(bundle);
    await verifyMacCefRuntime(join(app, 'Contents', 'Frameworks', `${workerName}.app`), { arch, signed: Boolean(signed) });
    if (signed) await runCommand('codesign', ['--verify', '--deep', '--strict', app]);
    console.log('Verified nested CEF framework and helper inventory');
  } catch (error) {
    console.error(`Desegnos macOS CEF: ${error.message}`);
    process.exitCode = error.exitCode ?? 1;
  }
}
