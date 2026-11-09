import { IMAGE_MIME_TYPES } from './generated/limits';

const SVG = 'http://www.w3.org/2000/svg';
const KEPT_NAMESPACES = new Set([SVG, 'http://www.w3.org/1999/xlink', 'http://www.w3.org/XML/1998/namespace']);

/** Editor SVGs (Inkscape, Illustrator, Figma) carry metadata, editor namespaces and doctypes
 *  the core refuses; keep only the drawing. The core still validates what remains. */
export function cleanSvg(source: string): string {
  const document = new DOMParser().parseFromString(source, 'image/svg+xml');
  const root = document.documentElement;
  if (root.namespaceURI !== SVG || root.localName !== 'svg' || document.querySelector('parsererror')) return source;
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_COMMENT | NodeFilter.SHOW_PROCESSING_INSTRUCTION);
  const removed: Node[] = [];
  for (let node: Node | null = root; node; node = walker.nextNode()) {
    if (!(node instanceof Element) || node.namespaceURI !== SVG || node.localName === 'metadata') { removed.push(node); continue; }
    for (const attribute of [...node.attributes]) {
      const declaration = attribute.namespaceURI === 'http://www.w3.org/2000/xmlns/';
      if (declaration ? attribute.name !== 'xmlns' && attribute.name !== 'xmlns:xlink' : attribute.namespaceURI !== null && !KEPT_NAMESPACES.has(attribute.namespaceURI)) node.removeAttributeNode(attribute);
    }
  }
  for (const node of removed) node.parentNode?.removeChild(node);
  return new XMLSerializer().serializeToString(root);
}

function base64(bytes: Uint8Array): string {
  let binary = '';
  for (let index = 0; index < bytes.length; index += 0x8000) binary += String.fromCharCode(...bytes.subarray(index, index + 0x8000));
  return btoa(binary);
}

export const svgDataUri = (source: string) => `data:image/svg+xml;base64,${base64(new TextEncoder().encode(cleanSvg(source)))}`;

/** A chosen, pasted or dropped picture file as the data URI the core stores. */
export async function pictureDataUri(file: File): Promise<string> {
  if (file.type === 'image/svg+xml' || /\.svg$/i.test(file.name)) return svgDataUri(await file.text());
  return `data:${file.type};base64,${base64(new Uint8Array(await file.arrayBuffer()))}`;
}

/** Types the picture pickers offer: everything the core stores as a layer picture. */
export const PICTURE_ACCEPT = [...IMAGE_MIME_TYPES, 'image/svg+xml', '.svg'].join(',');
