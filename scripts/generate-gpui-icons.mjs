import { readdirSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const folder = resolve(root, 'crates/desegnos-ui/assets/icons');
const wordmark = /^desegnos-wordmark-.*\.svg$/;

const names = readdirSync(folder)
  .filter(name => name.endsWith('.svg') && !wordmark.test(name))
  .map(name => name.slice(0, -'.svg'.length))
  .sort();
if (!names.length) throw new Error(`${folder} has no icons`);

const table = names
  .map(name => `    ("${name}", include_bytes!("../assets/icons/${name}.svg")),`)
  .join('\n');
writeFileSync(resolve(root, 'crates/desegnos-ui/src/icons.rs'), `use gpui::{prelude::*, px, svg, Rgba, SharedString, Svg};

pub const ICONS: &[(&str, &[u8])] = &[
${table}
];

pub fn icon(name: &str, size: f32, color: Rgba) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .flex_none()
        .w(px(size))
        .h(px(size))
        .text_color(color)
}
`);
console.log(`Wrote ${names.length} icons.`);
