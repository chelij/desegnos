// Regenerate from the pinned official Lucide npm package already present on disk.
// No package installation or network requests. Usage: node scripts/vendor-lucide-icons.mjs /path/to/lucide
import {readFileSync,writeFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {resolve,join} from 'node:path';
const root=resolve(process.argv[2]??'');
const pkg=JSON.parse(readFileSync(join(root,'package.json'),'utf8'));
if(pkg.name!=='lucide'||pkg.version!=='1.8.0'||pkg.license!=='ISC'||!pkg.repository?.url.includes('lucide-icons/lucide.git'))throw Error('Expected official lucide 1.8.0');
const require=createRequire(import.meta.url);
const {icons}=require(join(root,'dist/cjs/lucide.js'));
const exports=readFileSync(join(root,'dist/esm/iconsAndAliases.js'),'utf8');
const rows=[];
const escape=s=>String(s).replaceAll('&','&amp;').replaceAll('"','&quot;').replaceAll('<','&lt;').replaceAll('>','&gt;');
const tags=new Set(['path','circle','rect','polyline','line','ellipse','polygon']);
const geometry=new Set(['d','cx','cy','r','width','height','x','y','rx','ry','points','x1','x2','y1','y2','fill']);
const words=s=>s.replace(/([a-z0-9])([A-Z])/g,'$1 $2').replace(/([A-Z])([A-Z][a-z])/g,'$1 $2').toLowerCase();
for(const match of exports.matchAll(/export \{([^}]+)\} from '\.\/icons\/([^']+)\.js';/g)){
 const slug=match[2],names=match[1].split(',').map(n=>n.trim().replace('default as ',''));
 const nodes=icons[names[0]];
 if(!/^[a-z0-9-]+$/.test(slug)||!Array.isArray(nodes))throw Error('Invalid icon '+slug);
 let body='';
 for(const [tag,attrs,...children] of nodes){
  if(!tags.has(tag)||children.length)throw Error('Unexpected shape '+slug);
  const values=Object.entries(attrs).map(([k,v])=>{
   if(!geometry.has(k)||(k==='fill'&&v!=='currentColor')||/[\t\r\n]/.test(String(v)))throw Error('Unexpected attribute '+slug+' '+k);
   return k+'="'+escape(v)+'"';
  });
  body+='<'+tag+' '+values.join(' ')+'/>';
 }
 const aliases=[...new Set(names.map(words))].sort().join('|');
 rows.push([slug,aliases,body]);
}
rows.sort((a,b)=>a[0]<b[0]?-1:a[0]>b[0]?1:0);
if(rows.length!==1695||new Set(rows.map(r=>r[0])).size!==rows.length)throw Error('Unexpected icon inventory '+rows.length);
const dest=new URL('../crates/desegnos-core/assets/lucide/',import.meta.url);
writeFileSync(new URL('icons.tsv',dest),rows.map(r=>r.join('\t')).join('\n')+'\n');
writeFileSync(new URL('LICENSE',dest),readFileSync(join(root,'LICENSE')));
console.log('Vendored '+rows.length+' Lucide icons; data bytes '+Buffer.byteLength(rows.map(r=>r.join('\t')).join('\n')));
