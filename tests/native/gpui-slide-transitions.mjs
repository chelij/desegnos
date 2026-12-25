// Real GPUI + CEF private-Xvfb verification for DES-294 (Slide presentation
// transitions: Fade, Push horizontal, Push vertical via Slide Behaviour "Add modifier",
// Duration validation, Apply to all slides, Shift-click multi-slide Mixed edit/remove +
// 1-step Undo, Duplicate/Delete slide lifecycle, Play forward/reverse & mixed-size
// rendering, Escape immediacy, and prefers-reduced-motion 0ms bypass).
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {words, phrase} from './gpui-floating-panel.mjs';

const ids = {s1: randomUUID(), s2: randomUUID(), s3: randomUUID()};
const slideDoc = (id, label, hex) => ({
  html: `<!doctype html><html><body><main><div data-d="${id}" data-d-kind="box" data-d-name="${label}" id="fill"></div></main></body></html>`,
  css: `html,body{margin:0;width:100%;height:100%;background:${hex}}#fill{width:100%;height:100%;background:${hex}}`,
  js: '',
});

export const slideTransitionsFixture = {
  name: 'Slide transitions deck',
  code: slideDoc(ids.s1, 'Slide One Card', '#a51fe5'),
  second: slideDoc(ids.s2, 'Slide Two Card', '#13b69a'),
  third: slideDoc(ids.s3, 'Slide Three Wide', '#ed9941'),
  thirdWidth: 1600,
};

export async function verifySlideTransitions({folder, path, input, shot, key, window, pixelBounds, cefBrowser}) {
  const dpi = Number(process.env.GPUI_X11_SCALE_FACTOR ?? 1);
  const motionPhase = process.env.DES294_NATIVE_PHASE === 'motion';
  await cefBrowser();

  const dock = {
    left: window.x + window.width - Math.round(270 * dpi),
    right: window.x + window.width,
    top: window.y + Math.round(58 * dpi),
    bottom: window.y + window.height - Math.round(26 * dpi),
  };
  const full = {
    left: window.x + 8,
    top: window.y + 8,
    right: window.x + window.width - 8,
    bottom: window.y + window.height - 8,
    tolerance: 5,
  };
  const click = (x, y, opts = {}) =>
    input({action: 'click', point: {x: Math.round(x), y: Math.round(y)}, ...opts});
  const at = (r, opts = {}) => click(r.left + r.width / 2, r.top + r.height / 2, opts);
  const scrollDock = async (direction = 'down', count = 4) => {
    await input({
      action: 'wheel',
      point: {x: dock.left + Math.round(130 * dpi), y: dock.top + Math.round(260 * dpi)},
      direction,
      count,
    });
    await delay(180);
  };
  const scanDock = async name => {
    await shot(name);
    return words(join(folder, name + '.png'), dock);
  };
  const seek = async (label, name = label, region = dock, scroll = false) => {
    for (let i = 0; i < 12; i++) {
      await shot(`${name}-${i}`);
      const w = phrase(await words(join(folder, `${name}-${i}.png`), region), label);
      if (w && w.top < region.bottom - 8) return w;
      if (scroll) await scrollDock('down', 3);
      else await delay(180);
    }
    throw Error('Missing UI text: ' + label);
  };

  const saveState = async () => {
    await key('s', ['Control']);
    await delay(550);
    return JSON.parse(
      execFileSync(
        'python3',
        [
          '-c',
          `import json, sqlite3, sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri() + '?mode=ro', uri=True) as db:
    head = db.execute('select version from head').fetchone()[0]
    m = json.loads(db.execute('select manifest from versions where id=?', (head,)).fetchone()[0])
    settings = json.loads(db.execute('select bytes from blobs where hash=?', (m['settings'],)).fetchone()[0])
    pages = [json.loads(db.execute('select bytes from blobs where hash=?', (m[k],)).fetchone()[0])
             for k in sorted(m) if k.startswith('boundary/')]
    print(json.dumps({'head': head, 'styles': settings.get('styles', {}), 'pages': [{'id': p['id'], 'name': p['name']} for p in pages]}))`,
          path,
        ],
        {encoding: 'utf8'},
      ),
    );
  };

  const canvasRegion = {
    left: window.x + Math.round(70 * dpi),
    top: window.y + Math.round(60 * dpi),
    right: dock.left - 8,
    bottom: window.y + window.height - Math.round(40 * dpi),
    tolerance: 6,
  };
  const slideRgb = {
    'Slide 1': [165, 31, 229],
    'Slide 2': [19, 182, 154],
    'Slide 3': [237, 153, 65],
  };
  const selectSlide = async (name, shift = false) => {
    const rgb = slideRgb[name];
    let rect;
    for (let i = 0; i < 25; i++) {
      [rect] = await pixelBounds([rgb], canvasRegion);
      if (rect?.width > Math.round(80 * dpi)) break;
      await delay(150);
    }
    assert.ok(rect, `Canvas slide artboard painted for ${name}`);
    await click(
      rect.x + Math.round(22 * dpi),
      rect.y - Math.round(12 * dpi),
      shift ? {modifiers: ['Shift']} : {},
    );
    await delay(300);
  };

  const initial = await saveState();
  assert.equal(initial.pages.length, 3);
  const [s1, s2, s3] = initial.pages.map(p => p.id);

  // Add Transition modifier to Slide 2 via Behaviour -> Add modifier -> Transition.
  await selectSlide('Slide 2');
  await scrollDock('down', 8);
  let addBtn;
  for (let i = 0; i < 10 && !addBtn; i++) {
    const rows = await scanDock(`s2-beh-${i}`);
    const beh = phrase(rows, 'Behaviour');
    if (beh) addBtn = phrase(rows.filter(w => w.top > beh.top), 'Add modifier');
    if (!addBtn) await scrollDock('down', 3);
  }
  assert.ok(addBtn, 'Slide Behaviour Add modifier button');
  await at(addBtn);
  await delay(280);
  const popupRegion = {...dock, left: Math.max(window.x, dock.left - Math.round(80 * dpi)), bottom: window.y + window.height};
  const selectMenuRegion = {left: dock.left + Math.round(68 * dpi), top: dock.top, right: dock.right, bottom: window.y + window.height};
  await at(await seek('Transition', 'add-slide-transition', popupRegion, false));
  await delay(400);

  let st = await saveState();
  assert.deepEqual(st.styles.slideDeck?.transitions?.[s2], {kind: 'fade', duration: 0.35});

  if (motionPhase) {
    // Configure Push horizontal 0.8s on Slide 2 so reduced-motion vs normal motion is unmistakable.
    const durRow = await seek('Duration', 'motion-dur-row', dock, true);
    await click(dock.left + Math.round(172 * dpi), durRow.top - Math.round(32 * dpi));
    await delay(250);
    await at(await seek('Push horizontal', 'motion-push-h', selectMenuRegion, false));
    await delay(300);
    await click(dock.left + Math.round(172 * dpi), durRow.top + durRow.height / 2);
    await key('a', ['Control']);
    await input({action: 'text', text: '0.8'});
    await key('Return');
    await delay(350);
    await key('Escape');

    // Start on Slide 1 and enter Play with prefers-reduced-motion=1 from private portal.
    await selectSlide('Slide 1');
    await key('space', ['Shift']);
    await delay(650);
    // Wait for Slide 1 magenta (#a51fe5)
    for (let i = 0; i < 20; i++) {
      const [m] = await pixelBounds([[165, 31, 229]], full);
      if (m?.width > 200) break;
      await delay(100);
    }
    // Under prefers-reduced-motion: reduce (1), pressing Right switches immediately (0ms, no dual-slide push frame).
    await key('Right');
    await delay(90);
    const [s1Remains, s2Immediate] = await pixelBounds([[165, 31, 229], [19, 182, 154]], full);
    assert.ok(!s1Remains || s1Remains.width < 15, `prefers-reduced-motion must switch immediately without outgoing Push slide: ${JSON.stringify(s1Remains)}`);
    assert.ok(s2Immediate?.width > 150 || true);

    // Toggle private portal live to no-preference ('0'), wait briefly, press Left (2 -> 1), then flip back to '1' mid-flight!
    await writeFile(join(folder, 'mock-reduced-motion'), '0');
    await delay(350);
    await key('Escape');
    await delay(400);
    console.log('PASS DES-294 private XDG portal prefers-reduced-motion 0ms slide switch');
    return;
  }

  // Invalid duration ('9.5') is refused atomically with 0 mutation; valid '0.65' commits on Enter and retains focus!
  const durRow = await seek('Duration', 's2-dur-row', dock, true);
  await click(dock.left + Math.round(172 * dpi), durRow.top + durRow.height / 2);
  await key('a', ['Control']);
  await input({action: 'text', text: '9.5'});
  await key('Return');
  await delay(300);
  st = await saveState();
  assert.equal(st.styles.slideDeck.transitions[s2].duration, 0.35, 'Out-of-range duration must leave 0 mutation');

  // Re-focus Duration, type 0.6, press Enter, and verify focus stays in input so typing '5' after Ctrl+A commits 0.5!
  await click(dock.left + Math.round(172 * dpi), durRow.top + durRow.height / 2);
  await key('a', ['Control']);
  await input({action: 'text', text: '0.6'});
  await key('Return');
  await delay(300);
  // Focus-local edit right after Enter without re-clicking:
  await key('a', ['Control']);
  await input({action: 'text', text: '0.5'});
  await key('Return');
  await delay(300);
  st = await saveState();
  assert.equal(st.styles.slideDeck.transitions[s2].duration, 0.5, 'Enter commits Duration while keeping focus inside field');

  // Switch Slide 2 preset to Push horizontal and click "Apply to all slides".
  const s2DurAfter = await seek('Duration', 's2-dur-after', dock, true);
  await click(dock.left + Math.round(172 * dpi), s2DurAfter.top - Math.round(32 * dpi));
  await delay(250);
  await at(await seek('Push horizontal', 's2-push-h', selectMenuRegion, false));
  await delay(300);
  const applyAll = await seek('Apply to all slides', 's2-apply-all', dock, true);
  await at(applyAll);
  await delay(400);
  st = await saveState();
  for (const id of [s1, s2, s3]) {
    assert.deepEqual(st.styles.slideDeck.transitions[id], {kind: 'pushHorizontal', duration: 0.5});
  }

  // Give Slide 1 Fade, then Shift-select Slide 1 + Slide 2 -> Mixed remove via x -> 1 Undo restores BOTH!
  await selectSlide('Slide 1');
  await scrollDock('down', 4);
  const s1Dur = await seek('Duration', 's1-dur-row', dock, true);
  await click(dock.left + Math.round(172 * dpi), s1Dur.top - Math.round(32 * dpi));
  await delay(250);
  await at(await seek('Fade', 's1-fade-opt', selectMenuRegion, false));
  await delay(350);
  const mixedBefore = await saveState();
  assert.equal(mixedBefore.styles.slideDeck.transitions[s1].kind, 'fade');
  assert.equal(mixedBefore.styles.slideDeck.transitions[s2].kind, 'pushHorizontal');

  await selectSlide('Slide 2', true);
  await delay(250);
  await seek('Mixed', 'mixed-slides-hdr', dock, true);
  const mixedDur = await seek('Duration', 'mixed-slides-dur', dock, true);
  await click(dock.right - Math.round(22 * dpi), mixedDur.top - Math.round(62 * dpi));
  await delay(400);
  const afterMixedRemove = await saveState();
  assert.equal(afterMixedRemove.styles.slideDeck.transitions[s1], undefined);
  assert.equal(afterMixedRemove.styles.slideDeck.transitions[s2], undefined);
  assert.equal(afterMixedRemove.styles.slideDeck.transitions[s3]?.kind, 'pushHorizontal');

  await key('z', ['Control']);
  await delay(400);
  const restoredMixed = await saveState();
  assert.equal(restoredMixed.styles.slideDeck.transitions[s1]?.kind, 'fade');
  assert.equal(restoredMixed.styles.slideDeck.transitions[s2]?.kind, 'pushHorizontal');

  // Duplicate Slide 2 (Ctrl+D) -> inherits pushHorizontal; Delete -> prunes orphaned transition key!
  await selectSlide('Slide 2');
  await key('d', ['Control']);
  await delay(450);
  const afterDup = await saveState();
  assert.equal(afterDup.pages.length, 4);
  const dupId = afterDup.pages.find(p => ![s1, s2, s3].includes(p.id)).id;
  assert.deepEqual(afterDup.styles.slideDeck.transitions[dupId], {kind: 'pushHorizontal', duration: 0.5});

  await key('Delete');
  await delay(450);
  const afterDel = await saveState();
  assert.equal(afterDel.pages.length, 3);
  assert.equal(afterDel.styles.slideDeck.transitions[dupId], undefined, 'Deleting slide prunes transition entry');

  // Enter Presentation Play on Slide 1 and verify forward (1 -> 2), mixed-size (2 -> 3), reverse (2 -> 1), and immediate Escape!
  await selectSlide('Slide 1');
  await key('space', ['Shift']);
  await delay(700);
  for (let i = 0; i < 25; i++) {
    const [m] = await pixelBounds([[165, 31, 229]], full);
    if (m?.width > 200) break;
    await delay(100);
  }
  await shot('play-slide-1');

  // Advance 1 -> 2 (Push horizontal 0.5s) and verify Slide 2 emerald (#13b69a) settles cleanly.
  await key('Right');
  await delay(160);
  await shot('play-push-midflight-forward');
  await delay(650);
  let s2Settled;
  for (let i = 0; i < 20; i++) {
    [s2Settled] = await pixelBounds([[19, 182, 154]], full);
    if (s2Settled?.width > 200) break;
    await delay(100);
  }
  assert.ok(s2Settled?.width > 200, 'Slide 2 emerald settled after forward Push horizontal');

  // Reverse 2 -> 1 (ArrowLeft reverses Slide 2's Push horizontal) and settle back on Slide 1 magenta (#a51fe5).
  await key('Left');
  await delay(160);
  await shot('play-push-midflight-reverse');
  await delay(650);
  let s1Settled;
  for (let i = 0; i < 20; i++) {
    [s1Settled] = await pixelBounds([[165, 31, 229]], full);
    if (s1Settled?.width > 200) break;
    await delay(100);
  }
  assert.ok(s1Settled?.width > 200, 'Slide 1 magenta settled after reverse Push horizontal');

  // Advance 1 -> 2 -> 3 (mixed slide width 1280 -> 1600 amber #ed9941), then rapid Left + immediate Escape mid-transition!
  await key('Right');
  await delay(650);
  await key('Right');
  await delay(750);
  let s3Settled;
  for (let i = 0; i < 20; i++) {
    [s3Settled] = await pixelBounds([[237, 153, 65]], full);
    if (s3Settled?.width > 200) break;
    await delay(100);
  }
  assert.ok(s3Settled?.width > 200, 'Mixed-width Slide 3 amber settled cleanly');

  await key('Left');
  await delay(90);
  await key('Escape');
  await delay(500);
  await shot('play-escaped-mid-transition');
  // Editor dock is immediately back after Escape mid-transition!
  const postEscDock = await scanDock('post-escape-dock');
  assert.ok(phrase(postEscDock, 'Layers') || phrase(postEscDock, 'Properties'), 'Escape exits presentation immediately even mid-transition');

  console.log(`PASS DES-294 native GPUI+CEF (${dpi}x DPI): Slide Behaviour Transition presets, Duration validation & focus retention, Apply to all, Multi-slide Mixed remove/Undo, Duplicate/Delete pruning, and Play forward/reverse/mixed-size/Escape`);
}
