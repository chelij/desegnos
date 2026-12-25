import { createHash } from 'node:crypto';
import { access, cp, mkdir, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { runCommand } from './run.mjs';
import { toolchainEnvironment } from './toolchain.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const prototypeDir = join(root, '.tools/gpui-prototype');
const stampPath = join(prototypeDir, '.patch-stamp');

const CRATES = [
  { name: 'gpui', version: '0.2.2', patch: 'scripts/patches/gpui-0.2.2.patch' },
  { name: 'gpui-component', version: '0.5.1', patch: 'scripts/patches/gpui-component-0.5.1.patch' },
];

async function findCrateSource(registry, name, version) {
  const folder = `${name}-${version}`;
  try {
    for (const index of await readdir(registry)) {
      const candidate = join(registry, index, folder);
      try {
        await access(candidate);
        return candidate;
      } catch {}
    }
  } catch {}
  return null;
}

async function computeUpstreamDigest(source) {
  const hash = createHash('sha256');
  for (const file of ['Cargo.toml', '.cargo-checksum.json']) {
    try {
      hash.update(file);
      hash.update(await readFile(join(source, file)));
    } catch {}
  }
  return hash.digest('hex');
}

const env = toolchainEnvironment();
const registry = join(env.CARGO_HOME ?? join(homedir(), '.cargo'), 'registry/src');

const resolved = [];
const stampHash = createHash('sha256');
for (const entry of CRATES) {
  let source = await findCrateSource(registry, entry.name, entry.version);
  if (!source) {
    await runCommand('cargo', ['info', `${entry.name}@${entry.version}`], { cwd: tmpdir(), env });
    source = await findCrateSource(registry, entry.name, entry.version);
  }
  if (!source) throw Error(`Could not find ${entry.name} ${entry.version} in the Cargo cache`);
  const patchPath = join(root, entry.patch);
  const patchBytes = await readFile(patchPath);
  const upstreamDigest = await computeUpstreamDigest(source);
  stampHash.update(`${entry.name}@${entry.version}:${upstreamDigest}:`);
  stampHash.update(patchBytes);
  resolved.push({ ...entry, source, patchPath });
}

const expectedStamp = stampHash.digest('hex');
let existingStamp = '';
try {
  existingStamp = (await readFile(stampPath, 'utf8')).trim();
} catch {}

let allPresent = true;
for (const entry of resolved) {
  try {
    await access(join(prototypeDir, entry.name, 'Cargo.toml'));
  } catch {
    allPresent = false;
  }
}

if (existingStamp !== expectedStamp || !allPresent) {
  const applyEnv = { ...env, GIT_CEILING_DIRECTORIES: prototypeDir };
  delete applyEnv.GIT_DIR;
  delete applyEnv.GIT_WORK_TREE;
  await mkdir(prototypeDir, { recursive: true });
  for (const entry of resolved) {
    const dest = join(prototypeDir, entry.name);
    await rm(dest, { recursive: true, force: true });
    await cp(entry.source, dest, { recursive: true });
    await runCommand('git', ['apply', '--check', entry.patchPath], { cwd: dest, env: applyEnv });
    await runCommand('git', ['apply', entry.patchPath], { cwd: dest, env: applyEnv });
  }
  await writeFile(stampPath, `${expectedStamp}\n`);
}
