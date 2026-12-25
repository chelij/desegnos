// Standalone Website export -> real headless Chromium CDP verification for DES-299
// ("Scroll to section"). Exercises mouse + keyboard (Enter/Space), sticky header
// scroll-margin-top, nested scroll containers, Tab focus handoff without permanent
// outline ring, prefers-reduced-motion 0ms instant jump + mid-flight media snap,
// Desktop (1440x900) vs same-ID Phone (390x700) isolation, and hidden/deleted
// target safe no-op on <a href> triggers.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {spawn} from 'node:child_process';
import {createInterface} from 'node:readline';
import {mkdir, mkdtemp, readdir, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {withExport} from './responsive-browser.mjs';

const root = resolve(import.meta.dirname, '../..');
const folder = await mkdtemp(join(tmpdir(), 'des-scroll-section-'));
const env = {...process.env, DESEGNOS_DATA_DIR: join(folder, 'app-data')};
for (const key of ['DISPLAY', 'WAYLAND_DISPLAY', 'WAYLAND_SOCKET', 'XAUTHORITY', 'DBUS_SESSION_BUS_ADDRESS']) {
  delete env[key];
}
await mkdir(env.DESEGNOS_DATA_DIR, {recursive: true});

const child = spawn(process.env.DESEGNOS_NATIVE_BINARY ?? join(root, 'target/debug/desegnos'), ['--gpui-backend'], {
  env,
  stdio: ['pipe', 'pipe', 'inherit'],
});
let serial = 0;
const pending = new Map();
createInterface({input: child.stdout}).on('line', line => {
  let reply;
  try {
    reply = JSON.parse(line);
  } catch {
    return;
  }
  const p = pending.get(reply.id);
  if (p) {
    pending.delete(reply.id);
    reply.error ? p.reject(Error(JSON.stringify(reply.error))) : p.resolve(reply.value);
  }
});
child.on('exit', code => {
  for (const p of pending.values()) p.reject(Error('Backend exited ' + code));
  pending.clear();
});
const call = (command, args = {}) =>
  new Promise((resolveReply, reject) => {
    const id = ++serial;
    pending.set(id, {resolve: resolveReply, reject});
    child.stdin.write(JSON.stringify({id, command, args}) + '\n');
  });

const ids = Object.fromEntries(
  [
    'btnTrigger',
    'divTrigger',
    'linkTrigger',
    'wrappedTrigger',
    'nestedTrigger',
    'pricing',
    'faq',
    'nestedScroller',
    'nestedCard',
  ].map(name => [name, randomUUID()]),
);

const attr = (key, kind = 'box', label = key) =>
  `data-d="${ids[key]}" data-d-kind="${kind}" data-d-name="${label}"`;

const buildHtml = ({hideFaq = false, omitFaq = false} = {}) => `<!doctype html>
<html><head><meta charset="utf-8"></head><body>
  <header style="position:sticky;top:0;height:72px;background:#0f172a;color:#fff;z-index:10;display:flex;align-items:center;gap:12px;padding:0 16px">
    <button id="btn-trigger" type="button" ${attr('btnTrigger', 'button', 'Btn Pricing')}>Pricing</button>
    <div id="div-trigger" ${attr('divTrigger', 'box', 'Div Pricing')}>Div Pricing</div>
    <a id="link-trigger" href="https://example.invalid/away" ${attr('linkTrigger', 'text', 'Link FAQ')}>FAQ</a>
    <div id="wrapped-trigger" ${attr('wrappedTrigger', 'box', 'Wrapped Pricing')}><a id="wrapped-inner" href="https://example.invalid/wrapped">Wrapped</a></div>
    <button id="nested-trigger" type="button" ${attr('nestedTrigger', 'button', 'Nested Card')}>Nested</button>
  </header>
  <main>
    <div style="height:1400px;background:#e2e8f0">Hero Spacer</div>
    <section id="pricing" ${attr('pricing', 'box', 'Pricing Section')}>
      <h2>Pricing</h2>
      <button id="buy-now" type="button">Buy Now</button>
    </section>
    <div style="height:900px;background:#cbd5e1">Mid Spacer</div>
    ${
      omitFaq
        ? ''
        : `<section id="faq" ${hideFaq ? 'hidden' : ''} ${attr('faq', 'box', 'FAQ Section')}>
      <h2>FAQ</h2>
      <button id="ask-btn" type="button">Ask Question</button>
    </section>`
    }
    <div id="nested-scroller" ${attr('nestedScroller', 'box', 'Scroller')} style="height:220px;overflow-y:auto;border:2px solid #334155;margin:40px 0">
      <div style="height:520px;background:#f8fafc">Top of nested scroller</div>
      <article id="nested-card" ${attr('nestedCard', 'box', 'Target Card')} style="height:120px;background:#10b981">Nested Target Card</article>
      <div style="height:300px">Bottom padding</div>
    </div>
    <div style="height:1200px">Footer Spacer</div>
  </main>
</body></html>`;

const css = `
  html, body { margin: 0; scroll-behavior: smooth; }
  section { min-height: 440px; scroll-margin-top: 72px; background: #13b69a; padding: 24px; box-sizing: border-box; }
  [hidden] { display: none !important; }
`;
const js = 'window.__scrollProbeReady = true;';

let project, page, desktopSize, phoneSize;

const edit = async command => {
  const current = (await call('get_workspace')).project;
  const res = await call('edit_project', {revision: current.revision, command});
  project = res.project ?? (await call('get_workspace')).project;
};

const addScroll = async (sizeId, fromKey, toKey) => {
  await edit({
    type: 'add_pointer',
    pointer: {
      id: randomUUID(),
      from: {kind: 'element', pageId: page.id, sizeId, elementId: ids[fromKey]},
      to: {kind: 'element', pageId: page.id, sizeId, elementId: ids[toKey]},
      comment: '',
      kind: 'change',
      play: {
        kind: 'scrollToSection',
        settings: {owned: true, previousKind: 'change'},
      },
    },
  });
};

const exportSite = async label => {
  const state = await call('get_workspace');
  project = state.project;
  const destination = join(folder, label);
  await mkdir(destination, {recursive: true});
  let result = await call('prepare_export', {
    projectId: project.id,
    revision: project.revision,
    pageIds: [],
    preview: false,
    destination,
    buildBehaviours: false,
  });
  if (result.status === 'prepared') {
    await call('start_export', {jobId: result.jobId});
    for (let i = 0; i < 100; i++) {
      result = await call('get_export_job', {projectId: project.id});
      if (!['prepared', 'running', 'queued'].includes(result?.status)) break;
      await delay(80);
    }
  }
  assert.equal(result.status, 'ready', JSON.stringify(result));
  assert.equal(result.provider, null, 'built-in Scroll to section must never require an AI provider');
  const files = await readdir(destination, {recursive: true});
  const desktopHtml = files.find(f => f.endsWith(`index.desegnos-layout-${desktopSize.id.replaceAll('-', '')}.html`));
  const phoneHtml = files.find(f => f.endsWith(`index.desegnos-layout-${phoneSize.id.replaceAll('-', '')}.html`));
  const shellHtml = files.find(f => f === 'index.html' || f.endsWith('/index.html'));
  assert.ok(desktopHtml && phoneHtml && shellHtml, JSON.stringify(files));
  return {
    destination,
    files,
    desktopEntry: join(destination, desktopHtml),
    phoneEntry: join(destination, phoneHtml),
    shellEntry: join(destination, shellHtml),
  };
};

async function runInBrowser(entry, width, height, check) {
  await withExport(folder, entry, {allowScripts: true}, async ({call: cdp, evaluate, local}) => {
    await cdp('Emulation.setDeviceMetricsOverride', {
      width,
      height,
      deviceScaleFactor: 1,
      mobile: width < 600,
    });
    await cdp('Page.navigate', {url: local.url + '/' + entry.split('/').pop()});
    for (let i = 0; i < 80; i++) {
      if (await evaluate('document.readyState === "complete" && window.__scrollProbeReady === true')) break;
      await delay(40);
    }
    assert.equal(await evaluate('window.__scrollProbeReady'), true);
    const click = async selector => {
      const pt = await evaluate(`(() => {
        const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect();
        return [r.x + r.width / 2, r.y + r.height / 2];
      })()`);
      for (const type of ['mousePressed', 'mouseReleased']) {
        await cdp('Input.dispatchMouseEvent', {type, x: pt[0], y: pt[1], button: 'left', clickCount: 1});
      }
    };
    const key = async k => {
      const code = k === ' ' ? 'Space' : k;
      const vk = k === 'Tab' ? 9 : k === 'Enter' ? 13 : k === ' ' ? 32 : 0;
      for (const type of ['keyDown', 'keyUp']) {
        await cdp('Input.dispatchKeyEvent', {
          type,
          key: k,
          code,
          text: k === ' ' ? ' ' : undefined,
          windowsVirtualKeyCode: vk,
        });
      }
      await delay(60);
    };
    const waitScrollSettled = async () => {
      let last = -1;
      let stable = 0;
      for (let i = 0; i < 90; i++) {
        const y = await evaluate('window.scrollY');
        if (Math.abs(y - last) < 0.5 && y > 0) {
          stable++;
          if (stable >= 4) return y;
        } else {
          stable = 0;
        }
        last = y;
        await delay(35);
      }
      return evaluate('window.scrollY');
    };
    await check({cdp, evaluate, click, key, waitScrollSettled});
  });
}

try {
  ({project} = await call('new_untitled_project', {template: 'website', appearance: 'light'}));
  page = project.pages[0];
  desktopSize = page.sizes.find(s => s.label === 'Desktop') ?? page.sizes[0];
  phoneSize = page.sizes.find(s => s.label === 'Phone');
  assert.ok(desktopSize && phoneSize, 'Website template provides Desktop + Phone sizes');

  const initialHtml = buildHtml();
  for (const s of [desktopSize, phoneSize]) {
    await edit({
      type: 'set_layout_code',
      page_id: page.id,
      size_id: s.id,
      code: {html: initialHtml, css, js},
    });
  }

  // Configure Desktop-only ScrollToSection actions across button, div, <a href>, wrapped div > a, and nested scroller.
  await addScroll(desktopSize.id, 'btnTrigger', 'pricing');
  await addScroll(desktopSize.id, 'divTrigger', 'pricing');
  await addScroll(desktopSize.id, 'linkTrigger', 'faq');
  await addScroll(desktopSize.id, 'wrappedTrigger', 'pricing');
  await addScroll(desktopSize.id, 'nestedTrigger', 'nestedCard');

  await call('save_untitled_project', {
    name: 'Scroll Section Browser Test',
    path: join(folder, 'scroll-section.desegnos'),
  });

  const out1 = await exportSite('desktop-only');
  assert.ok(
    out1.files.some(f => f.includes(desktopSize.id.replaceAll('-', '')) && f.endsWith('.desegnos-scroll.js')),
    'Desktop layout emits desegnos-scroll.js',
  );
  assert.ok(
    !out1.files.some(f => f.includes(phoneSize.id.replaceAll('-', '')) && f.endsWith('.desegnos-scroll.js')),
    'Same-ID Phone layout without pointers must not emit desegnos-scroll.js',
  );

  // 1. Desktop (1440x900) full runtime checks.
  await runInBrowser(out1.desktopEntry, 1440, 900, async ({cdp, evaluate, click, key, waitScrollSettled}) => {
    // Non-native <div data-d> trigger gets keyboard accessibility role="button" + tabindex="0"
    assert.equal(await evaluate('document.getElementById("div-trigger").getAttribute("role")'), 'button');
    assert.equal(await evaluate('document.getElementById("div-trigger").getAttribute("tabindex")'), '0');

    // Mouse click on <button> smooth-scrolls to #pricing respecting sticky header scroll-margin-top: 72px,
    // transfers focus without a permanent outline ring, and hands sequential Tab directly to #buy-now.
    await click('#btn-trigger');
    await waitScrollSettled();
    const pricingTop = await evaluate('document.getElementById("pricing").getBoundingClientRect().top');
    assert.ok(Math.abs(pricingTop - 72) <= 4, `Expected #pricing at sticky offset 72px, got ${pricingTop}`);
    assert.equal(await evaluate('document.activeElement?.id'), 'pricing');
    assert.equal(await evaluate('getComputedStyle(document.getElementById("pricing")).outlineStyle'), 'none');
    await key('Tab');
    assert.equal(await evaluate('document.activeElement?.id'), 'buy-now');
    // Transient tabindex="-1" is cleaned up on blur!
    assert.equal(await evaluate('document.getElementById("pricing").hasAttribute("tabindex")'), false);

    // Keyboard Space on <div role="button"> trigger scrolls back to #pricing.
    await evaluate('window.scrollTo({top: 0, behavior: "instant"})');
    await evaluate('document.getElementById("div-trigger").focus()');
    await key(' ');
    await waitScrollSettled();
    assert.ok(Math.abs((await evaluate('document.getElementById("pricing").getBoundingClientRect().top')) - 72) <= 4);

    // Keyboard Enter on <a href="https://example.invalid/away"> prevents navigation and scrolls to #faq.
    const urlBefore = await evaluate('location.href');
    await evaluate('window.scrollTo({top: 0, behavior: "instant"})');
    await evaluate('document.getElementById("link-trigger").focus()');
    await key('Enter');
    await waitScrollSettled();
    assert.equal(await evaluate('location.href'), urlBefore, '<a href> navigation prevented');
    const faqTop = await evaluate('document.getElementById("faq").getBoundingClientRect().top');
    assert.ok(Math.abs(faqTop - 72) <= 4, `Expected #faq at 72px, got ${faqTop}`);

    // Wrapped div[data-d] > a inner click prevents navigation and scrolls to #pricing.
    await click('#wrapped-inner');
    await waitScrollSettled();
    assert.equal(await evaluate('location.href'), urlBefore);
    assert.ok(Math.abs((await evaluate('document.getElementById("pricing").getBoundingClientRect().top')) - 72) <= 4);

    // Nested scroll container (#nested-scroller overflow-y: auto) scrolls inner container to #nested-card.
    await click('#nested-trigger');
    await waitScrollSettled();
    await delay(350);
    const nestedScrollTop = await evaluate('document.getElementById("nested-scroller").scrollTop');
    assert.ok(nestedScrollTop > 200, `Expected nested scroller to scroll > 200px, got ${nestedScrollTop}`);

    // prefers-reduced-motion: reduce jumps in 0ms even when authored CSS sets html { scroll-behavior: smooth }.
    await evaluate('window.scrollTo({top: 0, behavior: "instant"})');
    await cdp('Emulation.setEmulatedMedia', {
      features: [{name: 'prefers-reduced-motion', value: 'reduce'}],
    });
    await click('#btn-trigger');
    const immediateTop = await evaluate('document.getElementById("pricing").getBoundingClientRect().top');
    assert.ok(
      Math.abs(immediateTop - 72) <= 4,
      `prefers-reduced-motion must jump immediately (0ms) over CSS smooth scroll, got top=${immediateTop}`,
    );

    // Live mid-flight prefers-reduced-motion toggle snaps an active smooth scroll immediately.
    await cdp('Emulation.setEmulatedMedia', {
      features: [{name: 'prefers-reduced-motion', value: 'no-preference'}],
    });
    await evaluate('window.scrollTo({top: 0, behavior: "instant"})');
    await click('#link-trigger');
    await delay(30);
    await cdp('Emulation.setEmulatedMedia', {
      features: [{name: 'prefers-reduced-motion', value: 'reduce'}],
    });
    await delay(40);
    const snappedFaqTop = await evaluate('document.getElementById("faq").getBoundingClientRect().top');
    assert.ok(Math.abs(snappedFaqTop - 72) <= 4, `mid-flight reduced-motion toggle must snap immediately, got ${snappedFaqTop}`);
  });

  // 2. Mobile (390x700) isolation: Phone layout has no ScrollToSection pointer, so #btn-trigger does not scroll.
  await runInBrowser(out1.phoneEntry, 390, 700, async ({evaluate, click}) => {
    await click('#btn-trigger');
    await delay(250);
    assert.equal(await evaluate('window.scrollY'), 0, 'Same-ID Phone layout must remain isolated');
  });

  // Now add an independent Phone-only ScrollToSection from btnTrigger -> faq and verify responsive parity.
  await addScroll(phoneSize.id, 'btnTrigger', 'faq');
  const outPhone = await exportSite('with-phone');
  await runInBrowser(outPhone.phoneEntry, 390, 700, async ({cdp, evaluate, click}) => {
    await cdp('Emulation.setEmulatedMedia', {
      features: [{name: 'prefers-reduced-motion', value: 'reduce'}],
    });
    await click('#btn-trigger');
    const faqTop = await evaluate('document.getElementById("faq").getBoundingClientRect().top');
    assert.ok(Math.abs(faqTop - 72) <= 4, `Phone btnTrigger must scroll to #faq (72px), got ${faqTop}`);
  });

  // 3. Hidden target & deleted target on <a href> trigger must safely preventDefault() as a zero-scroll no-op.
  await edit({
    type: 'set_layout_code',
    page_id: page.id,
    size_id: desktopSize.id,
    code: {html: buildHtml({hideFaq: true}), css, js},
  });
  const outHidden = await exportSite('hidden-target');
  await runInBrowser(outHidden.desktopEntry, 1440, 900, async ({evaluate, click}) => {
    const urlBefore = await evaluate('location.href');
    await click('#link-trigger');
    await delay(200);
    assert.equal(await evaluate('location.href'), urlBefore, 'hidden target <a href> must not navigate away');
    assert.equal(await evaluate('window.scrollY'), 0, 'hidden target must be a safe zero-scroll no-op');
  });

  await edit({
    type: 'set_layout_code',
    page_id: page.id,
    size_id: desktopSize.id,
    code: {html: buildHtml({omitFaq: true}), css, js},
  });
  const outDeleted = await exportSite('deleted-target');
  await runInBrowser(outDeleted.desktopEntry, 1440, 900, async ({evaluate, click}) => {
    const urlBefore = await evaluate('location.href');
    await click('#link-trigger');
    await delay(200);
    assert.equal(await evaluate('location.href'), urlBefore, 'deleted target <a href> must not navigate away');
    assert.equal(await evaluate('window.scrollY'), 0, 'deleted target must be a safe zero-scroll no-op');
  });

  ({project} = await call('new_untitled_project', {template:'website', appearance:'light'}));
  page=project.pages[0];desktopSize=page.sizes.find(s=>s.label==='Desktop')??page.sizes[0];phoneSize=page.sizes.find(s=>s.label==='Phone');
  // Fresh, materially distinct markup with an untagged hidden wrapper, authored tabindex, and wrapped native link with a separately painted icon.
  const html=`<!doctype html><html><head><meta charset="utf-8"></head><body>
  <header><button id="go" ${attr('btnTrigger','button')}>Go</button><div id="wrapped" ${attr('wrappedTrigger')}><a id="inner" href="#away">Section</a><span aria-hidden="true">→</span></div>
  <button id="hidden-go" ${attr('nestedTrigger','button')}>Hidden go</button><div id="region-trigger" ${attr('divTrigger')}>Region</div></header>
  <div style="height:1300px"></div><section id="pricing" ${attr('pricing')} tabindex="-1">Pricing<button id="inside">Inside</button></section>
  <div style="height:900px"></div><section id="faq" ${attr('faq')}>FAQ<button id="inside-faq">Inside FAQ</button></section>
  <div class="occluded"><section id="nested-card" ${attr('nestedCard')}>Hidden content</section></div><div style="height:1400px"></div></body></html>`;
  const styles='html,body{margin:0;scroll-behavior:smooth}header{position:sticky;top:0;display:flex;gap:20px;background:white;height:60px;z-index:1}section{min-height:350px;scroll-margin-top:60px;background:#54cc83}.occluded{display:none}#wrapped{display:flex;gap:8px}';
  for(const s of [desktopSize,phoneSize]) await edit({type:'set_layout_code',page_id:page.id,size_id:s.id,code:{html,css:styles,js:'window.__scrollProbeReady=true; document.getElementById("go").addEventListener("click",()=>window.authorCalls=(window.authorCalls||0)+1)'}});
  await addScroll(desktopSize.id,'btnTrigger','pricing');
  await addScroll(desktopSize.id,'wrappedTrigger','faq');
  await addScroll(desktopSize.id,'divTrigger','faq');
  let hiddenAccepted=false;
  try{await addScroll(desktopSize.id,'nestedTrigger','nestedCard');hiddenAccepted=true;}catch(e){console.log('PASS rejects CSS-hidden untagged wrapper',String(e))}
  console.log('CSS hidden untagged ancestor accepted:',hiddenAccepted);
  await call('save_untitled_project',{name:'Independent scroll matrix',path:join(folder,'independent.desegnos')});
  const out=await exportSite('matrix');
  await runInBrowser(out.desktopEntry,1440,900,async({cdp,evaluate,click,key,waitScrollSettled})=>{

    const reset=async()=>{await evaluate('window.scrollTo({top:0,behavior:"instant"})');await delay(200)};
    const read=async()=>JSON.parse(await evaluate('JSON.stringify({y:scrollY,price:pricing.getBoundingClientRect().top,faq:faq.getBoundingClientRect().top,focus:document.activeElement.id,hash:location.hash,calls:window.authorCalls||0,tab:pricing.getAttribute("tabindex")})'));
    const failures=[];
    const check=(name,actual,predicate)=>{console.log(name,JSON.stringify(actual));if(!predicate(actual))failures.push(name)};
    await cdp('Emulation.setEmulatedMedia',{features:[{name:'prefers-reduced-motion',value:'reduce'}]});
    await click('#go');await delay(120);check('normal click exact sticky and authored listener',await read(),a=>Math.abs(a.price-60)<4&&a.focus==='pricing'&&a.calls===1&&a.tab==='-1');
    await key('Tab');check('normal target next Tab',await read(),a=>a.focus==='inside');
    // Verify real inner anchor Space, then Enter, separately, with decorated wrapper.
    await reset();await evaluate('document.querySelector("#inner").focus({preventScroll:true})');await key(' ');await delay(350);
    check('wrapped icon link inner Space',await read(),a=>Math.abs(a.faq-60)<4&&a.focus==='faq'&&!a.hash);
    await reset();await evaluate('document.querySelector("#inner").focus({preventScroll:true})');await key('Enter');await delay(350);
    check('wrapped icon link inner Enter',await read(),a=>Math.abs(a.faq-60)<4&&a.focus==='faq'&&!a.hash);
    await reset();await evaluate('document.querySelector("#inner").setAttribute("aria-disabled","true")');await click('#inner');await delay(100);
    check('wrapped disabled link not scroll or navigate',await read(),a=>a.y===0&&!a.hash);
    await reset();await evaluate('document.querySelector("#inner").removeAttribute("aria-disabled");document.querySelector("#faq").style.visibility="collapse"');await click('#region-trigger');await delay(100);
    check('collapse hidden target safe no-op',await read(),a=>a.y===0&&a.focus!=='faq');
    await reset();await evaluate('document.querySelector("#faq").style.visibility="visible";document.querySelector("#faq").style.display="none"');await click('#region-trigger');await delay(100);
    check('display none target safe no-op',await read(),a=>a.y===0&&a.focus!=='faq');
    await reset();await evaluate('document.querySelector("#pricing").style.opacity="0"');await click('#go');await delay(100);
    check('opacity zero target safe no-op',await read(),a=>a.y===0&&a.focus!=='pricing');
    await reset();await evaluate('document.querySelector("#pricing").style.opacity="1";document.querySelector("#go").replaceWith(document.querySelector("#go").cloneNode(true))');await click('#go');await delay(100);
    check('author replaces trigger node same tag',await read(),a=>Math.abs(a.price-60)<4&&a.focus==='pricing');
    await reset();await evaluate('document.querySelector("#pricing").replaceWith(document.querySelector("#pricing").cloneNode(true))');await click('#go');await delay(100);
    check('author replaces target node same tag',await read(),a=>Math.abs(a.price-60)<4&&a.focus==='pricing');
    if(hiddenAccepted)failures.push('invalid CSS-hidden untagged target accepted');
    console.log('FAILURES',JSON.stringify(failures));assert.deepEqual(failures,[]);

  });

  console.log('PASS DES-299 browser runtime: mouse/Enter/Space, sticky scroll-margin-top, nested scroller, Tab focus handoff, reduced-motion 0ms + mid-flight snap, Desktop/Phone isolation, and hidden/deleted safe no-op');
} finally {
  child.stdin.end(JSON.stringify({id: ++serial, command: '__quit'}) + '\n');
  await rm(folder, {recursive: true, force: true}).catch(() => {});
}
