import { readdir } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { runCommand } from './run.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
const files = (await readdir(new URL('../tests/', import.meta.url)))
  .filter(name => name.endsWith('.test.mjs')).sort();
if (!files.length) throw new Error('No editor tests found.');
for (const file of files) await runCommand(process.execPath, [`tests/${file}`], { cwd: root });
