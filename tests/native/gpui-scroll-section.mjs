// Real GPUI + CEF private-Xvfb verification for DES-299 ("Scroll to section"
// via Pointer tool composer AND Properties Behaviour -> Add modifier -> Actions,
// locked_by_ancestry atomic zero-mutation refusal + read-only UI, 1-step Undo/Redo,
// raw PageCode & Phone layout isolation, and live PreviewCef / Play scrolling).
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {words, phrase} from './gpui-floating-panel.mjs';

const ids = Object.fromEntries(
  ['marker', 'cta', 'secondCta', 'pricing', 'faq', 'peer'].map(k => [k, randomUUID()]),
);
const layer = (k, name, kind = 'box') =>
  `data-d="${ids[k]}" data-d-kind="${kind}" data-d-name="${name}"`;
const rule = (k, body) => `[data-d="${ids[k]}"]{${body}}`;

const html = `<!doctype html><html><body><main>
  <div ${layer('marker', 'Top Marker')}></div>
  <button type="button" ${layer('cta', 'Hero CTA', 'button')}>See Pricing</button>
  <button type="button" ${layer('secondCta', 'Secondary CTA', 'button')}>Read FAQ</button>
  <section ${layer('pricing', 'Pricing Section')}>Pricing Content</section>
  <section ${layer('faq', 'FAQ Section')}>FAQ Content</section>
  <div ${layer('peer', 'Peer Box')}></div>
</main></body></html>`;

const css =
  'html,body{margin:0;background:#e2c191;scroll-behavior:smooth}main{position:relative;height:2400px}' +
  rule('marker', 'position:absolute;left:40px;top:40px;width:100px;height:80px;background:#a51fe5') +
  rule('cta', 'position:absolute;left:200px;top:80px;width:220px;height:90px;background:#1d48a5;color:#fff;border:0;font-size:24px') +
  rule('secondCta', 'position:absolute;left:460px;top:80px;width:220px;height:90px;background:#204177;color:#fff;border:0;font-size:24px') +
  // Target section visible on canvas for Pointer tool click AND tall scroll destination in Preview/Play:
  rule('pricing', 'position:absolute;left:200px;top:1150px;width:480px;height:260px;background:#13b69a;color:#fff;font-size:28px') +
  rule('faq', 'position:absolute;left:740px;top:240px;width:360px;height:200px;background:#ef521c;color:#fff;font-size:28px') +
  rule('peer', 'position:absolute;left:1140px;top:80px;width:140px;height:90px;background:#2493ff');

export const scrollSectionFixture = {
  name: 'Scroll section lab',
  code: {html, css, js: 'window.__scrollGuiAuthor = 1;'},
  phone: {
    html: `<!doctype html><html><body><button type="button" ${layer('cta', 'Phone CTA', 'button')}>Phone CTA</button><section ${layer('pricing', 'Phone Pricing')}>Phone Pricing</section></body></html>`,
    css: 'body{margin:0;background:#345981}section{margin-top:800px;height:240px;background:#13b69a}',
    js: '',
  },
};

export async function verifyScrollSection({folder, path, input, shot, key, window, pixelBounds, cefBrowser}) {
  const dpi = Number(process.env.GPUI_X11_SCALE_FACTOR ?? 1);
  await cefBrowser();

  const dock = {
    left: window.x + window.width - Math.round(270 * dpi),
    right: window.x + window.width,
    top: window.y + Math.round(62 * dpi),
    bottom: window.y + window.height - Math.round(28 * dpi),
  };
  const canvas = {
    left: window.x + Math.round(70 * dpi),
    right: dock.left,
    top: dock.top,
    bottom: dock.bottom,
  };
  const all = {
    left: window.x,
    top: window.y,
    right: window.x + window.width,
    bottom: window.y + window.height,
  };
  const click = (x, y) => input({action: 'click', point: {x: Math.round(x), y: Math.round(y)}});
  const at = r => click(r.left + r.width / 2, r.top + r.height / 2);
  const scrollDock = async (direction = 'down', count = 4) => {
    await input({
      action: 'wheel',
      point: {x: dock.left + Math.round(135 * dpi), y: direction === 'down' ? dock.bottom - Math.round(65 * dpi) : dock.top + Math.round(150 * dpi)},
      direction,
      count,
    });
    await delay(180);
  };
  const seek = async (label, name = label, region = dock, scrollDown = false) => {
    for (let i = 0; i < 11; i++) {
      await shot(`${name}-${i}`);
      const w = phrase(await words(join(folder, `${name}-${i}.png`), region), label);
      if (w && w.top < region.bottom - 8) return w;
      if (scrollDown) await scrollDock('down', 3);
      else await delay(180);
    }
    throw Error('Missing ' + label);
  };

  let anchor;
  for (let i = 0; i < 15 && !anchor; i++) {
    [anchor] = await pixelBounds([[165, 31, 229]], {...canvas, tolerance: 4});
    if (!anchor) await delay(250);
  }
  assert.ok(anchor, 'Top marker painted on CefCanvas');
  const scale = anchor.width / 100;
  const world = (x, y) => ({
    x: Math.round(anchor.x + (x - 40) * scale),
    y: Math.round(anchor.y + (y - 40) * scale),
  });
  const cw = (x, y) => {
    const p = world(x, y);
    return click(p.x, p.y);
  };

  const save = async () => {
    await key('s', ['Control']);
    await delay(600);
    return JSON.parse(
      execFileSync(
        'python3',
        [
          '-c',
          `import json, sqlite3, sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri() + '?mode=ro', uri=True) as db:
    m = json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0])
    print(json.dumps({k: db.execute('select bytes from blobs where hash=?', (v,)).fetchone()[0].decode()
                      for k, v in m.items() if k.startswith('code/') or k == 'pointers'}))`,
          path,
        ],
        {encoding: 'utf8'},
      ),
    );
  };
  const pointers = st => JSON.parse(st.pointers ?? '[]');
  const onlyPointersChanged = (before, after) => {
    for (const k of Object.keys(before).filter(k => k !== 'pointers')) {
      assert.equal(after[k], before[k], `Raw PageCode / sibling layout key ${k} must stay byte-identical`);
    }
  };

  const base = await save();
  const phase = process.env.GPUI_EDITOR_SCROLL_PHASE ?? 'behaviour';

  if (phase === 'pointer') {
    // Route A: Pointer tool -> click Secondary CTA (570, 125) -> click FAQ Section (920, 340) -> click "Scroll to section"
    await click(window.x + Math.round(50 * dpi), window.y + Math.round(398 * dpi));
    await delay(200);
    await cw(570, 125);
    await delay(250);
    await cw(920, 340);
    await delay(500);
    await shot('pointer-scroll-composer');
    const actionBtn = await seek('Scroll to section', 'pointer-scroll-btn', canvas, false);
    await at(actionBtn);
    await delay(550);

    const st = await save();
    assert.equal(pointers(st).length, 1);
    assert.equal(pointers(st)[0].play.kind, 'scrollToSection');
    assert.equal(pointers(st)[0].play.settings.owned, false);
    assert.equal(pointers(st)[0].to.elementId, ids.faq);
    onlyPointersChanged(base, st);

    // Delete pointer + 1-step Undo restores exact ScrollToSection pointer:
    await key('Delete');
    await delay(450);
    const removed = await save();
    assert.equal(pointers(removed).length, 0);
    onlyPointersChanged(base, removed);
    await key('z', ['Control']);
    await delay(350);
    assert.deepEqual(await save(), st);
    console.log(`PASS DES-299 Pointer tool composer Scroll to section + Delete/Undo (${dpi}x DPI)`);
    return;
  }

  // Route B: Properties Behaviour -> Add modifier -> Actions -> Scroll to section -> Pricing Section
  await cw(310, 125);
  await delay(450);
  await scrollDock('down', 10);
  let addBtn;
  for (let i = 0; i < 10 && !addBtn; i++) {
    await shot(`beh-scroll-${i}`);
    const rows = await words(join(folder, `beh-scroll-${i}.png`), dock);
    const beh = phrase(rows, 'Behaviour');
    if (beh) addBtn = phrase(rows.filter(w => w.top > beh.top), 'Add modifier');
    if (!addBtn) await scrollDock('down', 3);
  }
  assert.ok(addBtn, 'Behaviour Add modifier');
  await at(addBtn);
  await delay(320);
  const popupRegion = {...dock, left: Math.max(window.x, dock.left - Math.round(90 * dpi)), bottom: all.bottom};
  await at(await seek('Actions', 'scroll-actions-menu', popupRegion, true));
  await delay(280);
  await at(await seek('Scroll to section', 'scroll-action-opt', popupRegion, true));
  await delay(400);
  await at(await seek('Choose section', 'scroll-choose-target', dock, true));
  await delay(260);
  await at(await seek('Pricing Section', 'scroll-pricing-opt', popupRegion, false));
  await delay(650);

  const configured = await save();
  assert.equal(pointers(configured).length, 1);
  assert.equal(pointers(configured)[0].play.kind, 'scrollToSection');
  assert.equal(pointers(configured)[0].play.settings.owned, true);
  assert.equal(pointers(configured)[0].to.elementId, ids.pricing);
  onlyPointersChanged(base, configured);

  // Lock preflight (Ctrl+Shift+L): shows read-only summary, clicking remove x produces 0 mutation; unlock restores!
  await key('l', ['Control', 'Shift']);
  await delay(400);
  const lockedState = await save();
  const lockedHdr = await seek('Scroll to section', 'locked-scroll-hdr', dock, true);
  const lockedWords = await words(join(folder, 'locked-scroll-hdr-0.png'), dock);
  assert.ok(lockedWords.some(w => /locked|unlock/i.test(w.text)), 'Locked explanation shown under Behaviour');
  await click(dock.right - Math.round(22 * dpi), lockedHdr.top + lockedHdr.height / 2);
  await delay(350);
  assert.deepEqual(await save(), lockedState, 'Locked Scroll to section refuses removal with 0 mutation');
  await key('l', ['Control', 'Shift']);
  await delay(400);
  const unlockedState = await save();

  // Live PreviewCef (Ctrl+Return) AND Play (Shift+Space): clicking Hero CTA scrolls emerald Pricing Section (#13b69a) into view!
  const waitPaint = async (rgb, filter, region = all) => {
    const until = Date.now() + 9000;
    while (Date.now() < until) {
      const [r] = await pixelBounds([rgb], {...region, tolerance: 5});
      if (r && filter(r)) return r;
      await delay(130);
    }
    throw Error('No paint ' + rgb);
  };

  for (const surface of ['preview', 'play']) {
    if (surface === 'preview') await key('Return', ['Control']);
    else await key('space', ['Shift']);
    const frame = await waitPaint([226, 193, 145], r => r.width > Math.round(700 * dpi) && r.height > Math.round(420 * dpi));
    const ps = frame.width / 1440;
    const frameRegion = {
      left: frame.x,
      top: frame.y,
      right: frame.x + frame.width,
      bottom: frame.y + frame.height,
    };
    // Click Hero CTA at world (310, 125) inside live PreviewCef / Play surface:
    await click(frame.x + 310 * ps, frame.y + 125 * ps);
    const scrolledPricing = await waitPaint([19, 182, 154], r => r.width > Math.round(200 * ps) && r.y < frameRegion.top + frame.height * 0.65, frameRegion);
    assert.ok(scrolledPricing, `${surface}: emerald Pricing Section scrolled into upper viewport`);
    await shot(`${surface}-scrolled-to-pricing`);
    await key('Escape');
    await delay(650);
  }

  // Behaviour removal atomically deletes owned pointer; 1-step Undo restores it!
  await cw(310, 125);
  await delay(400);
  await scrollDock('down', 10);
  const targetRow = await seek('Target', 'remove-scroll-target', dock, true);
  await click(dock.right - Math.round(22 * dpi), targetRow.top - Math.round(32 * dpi));
  await delay(450);
  const afterRemove = await save();
  assert.equal(pointers(afterRemove).length, 0);
  onlyPointersChanged(unlockedState, afterRemove);
  await key('z', ['Control']);
  await delay(400);
  assert.equal(pointers(await save()).length, 1);

  console.log(`PASS DES-299 native GPUI+CEF (${dpi}x DPI): Behaviour Add modifier, lock refusal, PreviewCef + Play live scroll, and owned remove/Undo`);
}
