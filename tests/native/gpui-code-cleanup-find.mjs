// Real GPUI + CEF private-Xvfb verification for DES-65 (Code drawer Quick clean up
// preserving live PageCode artwork + modern CSS while pruning dead rules/keyframes
// with 1-step Undo/Redo) and DES-313 (multiline selection Ctrl+F crash fix and
// 260px minimum-width 2-row header unclipped Apply/Close/Clean up controls).
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync, spawn} from 'node:child_process';
import {once} from 'node:events';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {words, phrase, clipboardText} from './gpui-floating-panel.mjs';

const heroId = randomUUID();
const peerId = randomUUID();
const html = `<!doctype html><html><body><main class="desegnos-page"><section class="hero" data-d="${heroId}" data-d-kind="box" data-d-name="Hero Box">Hero</section><div class="peer" data-d="${peerId}" data-d-kind="box" data-d-name="Peer Box">Peer</div></main></body></html>`;
const css = [
  'html, body { margin: 0; background: #ece7de; }',
  '.hero {',
  '  position: absolute;',
  '  left: 60px;',
  '  top: 70px;',
  '  width: 220px;',
  '  height: 140px;',
  '  background: #a51fe5;',
  '  animation: liveHeroPulse 4s linear infinite;',
  '}',
  ':is(.hero, .unused-branch) { color: #ffffff; }',
  '.peer {',
  '  position: absolute;',
  '  left: 340px;',
  '  top: 70px;',
  '  width: 200px;',
  '  height: 140px;',
  '  background: #13b69a;',
  '}',
  '.never-matches-dead-rule {',
  '  color: #ef4444;',
  '  animation: unusedDeadSpin 2s linear;',
  '}',
  '@keyframes unusedDeadSpin {',
  '  from { opacity: 0; }',
  '  to { opacity: 1; }',
  '}',
  '@keyframes liveHeroPulse {',
  '  from { opacity: 1; }',
  '  to { opacity: 1; }',
  '}',
].join('\n');

export const codeCleanupFindFixture = {
  code: {html, css, js: 'window.__liveCodeDrawerProbe = 1;'},
  phone: {
    html,
    css: 'html,body{margin:0;background:#345981}.hero{width:120px;height:80px;background:#a51fe5}.peer{width:120px;height:80px;background:#13b69a}',
    js: '',
  },
};

export async function verifyCodeCleanupFind({folder, path, input, shot, key, window, pixelBounds, cefBrowser}) {
  const dpi = Number(process.env.GPUI_X11_SCALE_FACTOR ?? 1);
  assert.match(process.env.DISPLAY ?? '', /^:(9\d|[1-9]\d{2,})(\.\d+)?$/);
  assert.notEqual(process.env.DISPLAY, process.env.DESEGNOS_DESKTOP_DISPLAY);

  // Keep the GTK clipboard owner alive through the physical paste. Never
  // write a user clipboard; the private-display checks above are mandatory.
  const pastePrivate = async text => {
    const owner = spawn('python3', ['-c', `import ctypes as c,sys
gtk=c.CDLL("libgtk-3.so.0")
assert gtk.gtk_init_check(None,None)
def bind(n,a,r):
 f=getattr(gtk,n);f.argtypes=a;f.restype=r;return f
atom=bind("gdk_atom_intern_static_string",[c.c_char_p],c.c_void_p)(b"CLIPBOARD")
clip=bind("gtk_clipboard_get",[c.c_void_p],c.c_void_p)(atom)
data=sys.stdin.buffer.read()
bind("gtk_clipboard_set_text",[c.c_void_p,c.c_char_p,c.c_int],None)(clip,data,len(data))
print("READY",flush=True)
gtk.gtk_main()`],{stdio:['pipe','pipe','inherit']});
    const exited=once(owner,'exit');
    owner.stdin.end(text);
    try {
      await Promise.race([once(owner.stdout,'data'),delay(2000).then(()=>{throw Error('private clipboard not ready')})]);
      await key('v',['Control']); await delay(250);
    } finally {
      owner.kill(); await exited;
    }
  };
  const workerPid = await cefBrowser();
  const canvasCrop = {
    left: window.x + Math.round(60 * dpi),
    top: window.y + Math.round(50 * dpi),
    right: window.x + window.width - Math.round(250 * dpi),
    bottom: window.y + window.height - Math.round(28 * dpi),
    tolerance: 4,
  };

  const assertLiveArtworkPainted = async label => {
    let heroRect, peerRect;
    for (let i = 0; i < 20; i++) {
      [heroRect, peerRect] = await pixelBounds([[165, 31, 229], [19, 182, 154]], canvasCrop);
      if (heroRect?.width >= 20 && peerRect?.width >= 20) return;
      await delay(150);
    }
    assert.fail(`${label}: live Hero/Peer artwork missing on CefCanvas (${JSON.stringify({heroRect, peerRect})})`);
  };

  await assertLiveArtworkPainted('initial paint');

  const saveAndRead = async () => {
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
    out = {k: db.execute('select bytes from blobs where hash=?', (v,)).fetchone()[0].decode()
           for k, v in m.items() if k.startswith('code/')}
    print(json.dumps({'head': head, 'files': out}))`,
          path,
        ],
        {encoding: 'utf8'},
      ),
    );
  };
  const desktopFiles = snap => {
    const htmlKey = Object.keys(snap.files).find(
      k => k.endsWith('index.html') && snap.files[k].includes('Hero Box') && snap.files[k.replace('index.html', 'styles.css')].includes('liveHeroPulse'),
    );
    assert.ok(htmlKey, 'locate Desktop code files in saved manifest');
    const prefix = htmlKey.slice(0, -'index.html'.length);
    return {
      html: snap.files[prefix + 'index.html'],
      css: snap.files[prefix + 'styles.css'],
      js: snap.files[prefix + 'script.js'],
    };
  };

  const baseline = await saveAndRead();
  assert.ok(desktopFiles(baseline).css.includes('.never-matches-dead-rule'));
  assert.ok(desktopFiles(baseline).css.includes('unusedDeadSpin'));

  // 1. Open Code drawer (Ctrl+`) and drag splitter to minimum width (260px).
  await key('grave', ['Control']);
  await delay(450);

  const settingsPath = join(process.env.DESEGNOS_DATA_DIR, 'project-settings.json');
  const readLayout = async () => JSON.parse(await readFile(settingsPath, 'utf8')).editorLayout;
  let initialLayout = await readLayout();
  const dockW = initialLayout?.dockWidth ?? 264;
  const initCodeW = initialLayout?.codeWidth ?? 480;
  const splitterX = Math.round(window.x + window.width - (dockW + initCodeW) * dpi + 3 * dpi);
  const splitterY = Math.round(window.y + 320 * dpi);
  await input({
    action: 'drag',
    from: {x: splitterX, y: splitterY},
    to: {x: splitterX + Math.round(320 * dpi), y: splitterY},
  });
  await delay(350);

  const minLayout = await readLayout();
  const minW = minLayout?.codeWidth ?? 0;
  assert.ok(minW >= 258 && minW <= 266, `Code drawer must clamp to MIN_WIDTH=260, got ${minW}`);
  const actualDockW = minLayout?.dockWidth ?? dockW;
  const drawerLeft = Math.round(window.x + window.width - (actualDockW + minW) * dpi);
  const drawerRight = Math.round(window.x + window.width - actualDockW * dpi);
  const headerCrop = {
    left: drawerLeft,
    top: window.y + Math.round(36 * dpi),
    right: drawerRight,
    bottom: window.y + Math.round(135 * dpi),
  };
  const drawerCrop = {
    left: drawerLeft,
    top: headerCrop.top,
    right: drawerRight,
    bottom: window.y + window.height - Math.round(24 * dpi),
  };

  await shot('code-min-width-header');
  const headerWords = await words(join(folder, 'code-min-width-header.png'), headerCrop);
  const findControl = (list, label) =>
    phrase(list, label) ?? (label === 'Clean up' ? phrase(list, 'Cleanup') : null);
  for (const label of ['HTML', 'CSS', 'JS', 'Find', 'Format', 'Clean up']) {
    const hit = findControl(headerWords, label);
    assert.ok(hit, `Control '${label}' must be visible and unclipped at 260px width (found: ${headerWords.map(w => w.text).join(' ')})`);
    assert.ok(
      hit.left >= drawerLeft - 2 && hit.left + hit.width <= drawerRight + 2,
      `Control '${label}' [${hit.left}, ${hit.left + hit.width}] clipped outside [${drawerLeft}, ${drawerRight}]`,
    );
  }
  // Disabled Apply button renders its light-accent pill on row 1 with room to its right for Close (x).
  const [disabledApplyPill] = await pixelBounds([[152, 193, 232]], {...headerCrop, tolerance: 22});
  assert.ok(
    disabledApplyPill && disabledApplyPill.width >= Math.round(36 * dpi),
    `Apply pill must be unclipped at 260px width: ${JSON.stringify(disabledApplyPill)}`,
  );
  assert.ok(
    disabledApplyPill.x + disabledApplyPill.width + Math.round(20 * dpi) <= drawerRight + 4,
    `Room for Close (x) button to the right of Apply at 260px width: applyRight=${disabledApplyPill.x + disabledApplyPill.width}, drawerRight=${drawerRight}`,
  );

  // 2. Switch to CSS tab at 260px width, select multiline CSS, and press Ctrl+F (DES-313 crash repro).
  const cssTab = phrase(headerWords, 'CSS');
  const click = pt => input({action: 'click', point: {x: Math.round(pt.x), y: Math.round(pt.y)}});
  await click({x: cssTab.left + cssTab.width / 2, y: cssTab.top + cssTab.height / 2});
  await delay(250);

  // Focus editor body, make a local dirty draft edit at top, then select multiple lines and press Ctrl+F.
  await click({x: drawerLeft + Math.round(90 * dpi), y: headerCrop.bottom + Math.round(45 * dpi)});
  await delay(150);
  await key('Home', ['Control']);
  await pastePrivate('   \n/* dirty-multiline-find */\n');
  await delay(180);
  await key('a', ['Control']);
  await delay(150);
  // Ctrl+F with the entire multiline stylesheet selected MUST NOT panic in shape_line!
  await key('f', ['Control']);
  await delay(400);
  await shot('multiline-ctrl-f-open');

  // Prove the GPUI window and live CEF worker survived without crashing, and Find seeded single-line text!
  await cefBrowser(workerPid);
  await key('c', ['Control']);
  await delay(220);
  const seededQuery = await clipboardText();
  assert.ok(seededQuery && !seededQuery.includes('\n') && !seededQuery.includes('\r'), `Find seed must be single-line, got ${JSON.stringify(seededQuery)}`);
  assert.equal(seededQuery, '/* dirty-multiline-find */', 'Find skips leading whitespace-only selection line');
  await key('a', ['Control']);
  await pastePrivate('AAA\r\nBBB\rCCC\nDDD');
  await key('a', ['Control']);
  await key('c', ['Control']);
  await delay(200);
  assert.equal(await clipboardText(), 'AAA BBB CCC DDD', 'Physical Find paste preserves each newline boundary');

  // Escape dismisses Find bar and returns focus to Code editor with dirty draft intact; local Undo reverts dirty comment.
  await key('Escape');
  await delay(200);
  await key('z', ['Control']);
  await delay(220);

  // 3. Open Clean up menu at 260px minimum width, verify menu is unclipped, and run Quick clean up (DES-65).
  const cleanupBtn = findControl(headerWords, 'Clean up');
  await click({x: cleanupBtn.left + cleanupBtn.width / 2, y: cleanupBtn.top + cleanupBtn.height / 2});
  await delay(300);
  await shot('cleanup-menu-at-260px');
  const menuWords = await words(join(folder, 'cleanup-menu-at-260px.png'), drawerCrop);
  const quickBtn = phrase(menuWords, 'Quick clean up') ?? phrase(menuWords, 'Quick cleanup');
  const aiBtn = phrase(menuWords, 'AI clean up') ?? phrase(menuWords, 'Al clean up') ?? phrase(menuWords, 'dead code');
  assert.ok(quickBtn && aiBtn, `Quick clean up and AI clean up must both render inside 260px drawer (found: ${menuWords.map(w => w.text).join(' ')})`);
  assert.ok(quickBtn.left >= drawerLeft && quickBtn.left + quickBtn.width <= drawerRight, 'Quick clean up unclipped at 260px');

  await click({x: quickBtn.left + quickBtn.width / 2, y: quickBtn.top + quickBtn.height / 2});
  await delay(500);
  await shot('after-quick-cleanup');

  // Both Hero and Peer MUST remain painted on CefCanvas and present in saved PageCode!
  await assertLiveArtworkPainted('after Quick clean up');
  const cleanedSnap = await saveAndRead();
  const cleanedDesktop = desktopFiles(cleanedSnap);
  assert.ok(cleanedDesktop.html.includes(heroId) && cleanedDesktop.html.includes(peerId), 'live HTML hooks preserved');
  assert.ok(cleanedDesktop.css.includes('.hero') && cleanedDesktop.css.includes(':is(.hero, .unused-branch)') && cleanedDesktop.css.includes('.peer'));
  assert.ok(cleanedDesktop.css.includes('liveHeroPulse'), 'live @keyframes preserved');
  assert.ok(!cleanedDesktop.css.includes('never-matches-dead-rule'), 'dead CSS rule removed');
  assert.ok(!cleanedDesktop.css.includes('unusedDeadSpin'), 'dead @keyframes removed');

  // Canvas 1-step Undo / Redo across Quick clean up:
  await click({x: window.x + Math.round(120 * dpi), y: window.y + Math.round(120 * dpi)});
  await delay(180);
  await key('z', ['Control']);
  await delay(400);
  const undoneSnap = await saveAndRead();
  assert.ok(desktopFiles(undoneSnap).css.includes('never-matches-dead-rule'), '1-step Undo restores pruned CSS rule');
  assert.ok(desktopFiles(undoneSnap).css.includes('unusedDeadSpin'), '1-step Undo restores pruned @keyframes');
  await key('z', ['Control', 'Shift']);
  await delay(400);
  const redoneSnap = await saveAndRead();
  assert.ok(!desktopFiles(redoneSnap).css.includes('never-matches-dead-rule'), '1-step Redo reapplies cleanup');
  await assertLiveArtworkPainted('after Undo/Redo');

  // 4. Physical Apply and Close (x) clicks at 260px minimum width!
  await click({x: drawerLeft + Math.round(90 * dpi), y: headerCrop.bottom + Math.round(45 * dpi)});
  await delay(150);
  await key('End', ['Control']);
  await key('Return');
  await input({action: 'text', text: '/* applied-at-260px */'});
  await delay(220);
  await shot('dirty-before-260px-apply');
  const dirtyHeader = await words(join(folder, 'dirty-before-260px-apply.png'), headerCrop);
  const [activeApplyPill] = await pixelBounds([[18, 121, 217], [37, 99, 235]], {...headerCrop, tolerance: 35});
  const liveApply = phrase(dirtyHeader, 'Apply') ?? (activeApplyPill ? {
    left: activeApplyPill.x,
    top: activeApplyPill.y,
    width: activeApplyPill.width,
    height: activeApplyPill.height,
  } : null);
  assert.ok(liveApply, 'Active Apply button visible at 260px');
  await click({x: liveApply.left + liveApply.width / 2, y: liveApply.top + liveApply.height / 2});
  await delay(450);
  const appliedSnap = await saveAndRead();
  assert.ok(desktopFiles(appliedSnap).css.includes('/* applied-at-260px */'), 'Physical click on Apply at 260px width committed draft');

  // Physical click on Close (x) button at top-right of 260px Code drawer closes the drawer cleanly!
  const closeX = drawerRight - Math.round(18 * dpi);
  const closeY = liveApply.top + liveApply.height / 2;
  await click({x: closeX, y: closeY});
  await delay(350);
  await shot('closed-from-260px-header');
  const afterCloseWords = await words(join(folder, 'closed-from-260px-header.png'), headerCrop);
  assert.ok(!findControl(afterCloseWords, 'Clean up'), 'Physical click on Close (x) at 260px width closed the Code drawer');

  console.log(`PASS DES-65 & DES-313 native GPUI+CEF (${dpi}x DPI): 260px header unclipped Apply/Close/Clean up, multiline Ctrl+F zero-crash, and Quick clean up live artwork preservation + Undo/Redo`);
}
