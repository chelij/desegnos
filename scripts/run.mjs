import { spawn } from 'node:child_process';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { toolchainEnvironment } from './toolchain.mjs';

let preparedGpui;
export async function runCommand(program, args, { env = toolchainEnvironment(), capture = false, cwd } = {}) {
  const root = fileURLToPath(new URL('../', import.meta.url));
  const workspaceCommand = program === 'cargo';
  if (workspaceCommand && !args.some(arg => ['--help','-h','--version','-V'].includes(arg)) && resolve(cwd ?? process.cwd()) === resolve(root)) {
    preparedGpui ??= runCommand(process.execPath, [resolve(root, 'scripts/prepare-gpui.mjs')], {env, cwd: root});
    await preparedGpui;
  }
  const child = spawn(program, args, { cwd, env, stdio: ['inherit', capture ? 'pipe' : 'inherit', 'inherit'] });
  let output = '';
  if (capture) child.stdout.setEncoding('utf8').on('data', chunk => { output += chunk; });
  await new Promise((accept, reject) => {
    child.once('error', reject);
    child.once('close', (code, signal) => code === 0 ? accept() : reject(Object.assign(new Error(`${program} failed (${signal ?? code}).`), { exitCode: code ?? 1 })));
  });
  return output;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [program, ...args] = process.argv.slice(2);
  const env = toolchainEnvironment();
  try {
    if (!program) throw new Error('Usage: node scripts/run.mjs <cargo|program> [...args]');
    await runCommand(program, args, { env });
  } catch (error) { console.error(error.message); process.exitCode = error.exitCode ?? 1; }
}
