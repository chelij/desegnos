import { spawn } from 'node:child_process';
import { chmod, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

export function decodeSigningKey(rawKey) {
  const trimmed = rawKey.trim();
  if (trimmed.startsWith('untrusted comment:')) return `${trimmed}\n`;
  const decoded = Buffer.from(trimmed, 'base64').toString('utf8').trim();
  if (!decoded.startsWith('untrusted comment:')) {
    throw new Error('Signing key must be a minisign secret key (raw or base64-encoded).');
  }
  return `${decoded}\n`;
}

export function encodeUpdaterSignature(minisigText) {
  return Buffer.from(`${minisigText.trim()}\n`, 'utf8').toString('base64');
}

function runMinisign(args, { input, env }) {
  return new Promise((resolve, reject) => {
    const child = spawn('minisign', args, { env, stdio: ['pipe', 'inherit', 'pipe'] });
    let stderr = '';
    child.stderr.on('data', chunk => { stderr += chunk.toString(); });
    child.once('error', error => {
      reject(new Error(`Could not run minisign: ${error.message}. Install minisign to sign release artifacts.`));
    });
    child.once('close', code => {
      if (code === 0) resolve();
      else reject(new Error(`minisign failed (${code}): ${stderr.trim()}`));
    });
    if (input !== undefined) child.stdin.end(input);
    else child.stdin.end();
  });
}

export async function signArtifact(artifactPath, {
  env = process.env,
  runner = runMinisign,
} = {}) {
  const rawKey = env.DESEGNOS_SIGNING_PRIVATE_KEY || env.TAURI_SIGNING_PRIVATE_KEY;
  if (!rawKey) {
    throw new Error('Set DESEGNOS_SIGNING_PRIVATE_KEY or TAURI_SIGNING_PRIVATE_KEY to sign release artifacts.');
  }
  const password = env.DESEGNOS_SIGNING_PRIVATE_KEY_PASSWORD ?? env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? '';
  const dir = await mkdtemp(join(tmpdir(), 'desegnos-sign-'));
  try {
    const keyFile = join(dir, 'release.key');
    const minisigFile = join(dir, 'artifact.minisig');
    await writeFile(keyFile, decodeSigningKey(rawKey), { mode: 0o600 });
    await chmod(keyFile, 0o600).catch(() => {});
    const args = ['-S', '-s', keyFile, '-m', artifactPath, '-x', minisigFile];
    await runner(args, { input: password ? `${password}\n` : undefined, env });
    const minisigText = await readFile(minisigFile, 'utf8');
    const sigPath = `${artifactPath}.sig`;
    await writeFile(sigPath, `${encodeUpdaterSignature(minisigText)}\n`, 'utf8');
    return sigPath;
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}
