// Visual parity sweep: replay the React/Tauri canvas smoke states on the native GPUI editor.
//
// tests/native/canvas-smoke.mjs screenshotted 41 states of the React editor. This script drives
// the GPUI app through the same states, in the same order, and writes one window-cropped PNG per
// state into test-results/visual-audit/gpui/ using the same NN-<step>.png names.
//
// The GPUI app runs on its own Xvfb display and private XDG/store, driven by physical XTest input
// (tests/native/x11-input.py), never the developer's desktop display.
import assert from 'node:assert/strict';
import {spawn, execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {createWriteStream} from 'node:fs';
import {mkdir, mkdtemp, writeFile, stat, readdir} from 'node:fs/promises';
import {join, extname} from 'node:path';
import {fileURLToPath} from 'node:url';
import {setTimeout as delay} from 'node:timers/promises';
import {createPrivateXdg, desktopState, checkDesktop, stopGroup, exit as childExit} from '../../scripts/native-guard.mjs';
import {resolveXvfbRun, resolveDbusRunSession, xvfbEnvironment} from '../../scripts/xvfb.mjs';

const exec = promisify(execFile);
const root = fileURLToPath(new URL('../../', import.meta.url));
// GPUI_VISUAL_THEME=dark captures the dark theme into test-results/visual-audit/gpui-dark/.
const THEME = process.env.GPUI_VISUAL_THEME === 'dark' ? 'dark' : 'light';

async function staleBinaries() {
  const modified = async path => { try { return (await stat(path)).mtimeMs; } catch { return 0; } };
  const built = Math.min(await modified(join(root, 'target/debug/desegnos-gpui')), await modified(join(root, 'target/debug/desegnos')));
  if (!built) return true;
  const sources = [join(root, 'Cargo.toml'), join(root, 'Cargo.lock'), join(root, 'scripts/prepare-gpui.mjs')];
  for (const file of await readdir(join(root, 'crates'), {recursive: true})) {
    if (extname(file) === '.rs' || file.endsWith('Cargo.toml')) sources.push(join(root, 'crates', file));
  }
  for (const file of sources) if (await modified(file) > built) return true;
  return false;
}

if (!process.argv.includes('--isolated')) {
  // The outer process owns the virtual display, the private session and the evidence folder.
  if (await staleBinaries()) {
    console.log('Building the native binaries…');
    const build = spawn('node', [join(root, 'scripts/gpui.mjs'), 'build'], {cwd: root, stdio: 'inherit'});
    assert.equal(await childExit(build), 0, 'The native build failed');
  }
  const evidence = await mkdtemp(join(root, 'test-results/gpui-visual-'));
  const scratch = join(evidence, 'session');
  await mkdir(scratch);
  const before = await desktopState();
  const env = xvfbEnvironment({
    ...process.env,
    GPUI_VISUAL_EVIDENCE: evidence,
    GPUI_VISUAL_SHOTS: join(root, `test-results/visual-audit/gpui${THEME === 'light' ? '' : `-${THEME}`}`),
    DESEGNOS_DESKTOP_DISPLAY: process.env.DISPLAY ?? '',
    WEBKIT_DISABLE_DMABUF_RENDERER: '1',
    LIBGL_ALWAYS_SOFTWARE: '1',
    GALLIUM_DRIVER: 'llvmpipe',
  });
  await createPrivateXdg(scratch, env);
  env.DESEGNOS_DATA_DIR = join(scratch, 'app-data');
  await mkdir(env.DESEGNOS_DATA_DIR);
  await mkdir(join(evidence, 'projects'));
  await writeFile(join(env.DESEGNOS_DATA_DIR, 'project-settings.json'), JSON.stringify({
    defaultProjectLocation: join(evidence, 'projects'),
    editorTheme: THEME,
  }));
  const child = spawn(resolveXvfbRun(), ['-d', '-e', join(evidence, 'xvfb.log'), '-s', '-screen 0 1600x1100x24',
    resolveDbusRunSession(), '--', process.execPath, fileURLToPath(import.meta.url), '--isolated'],
    {cwd: root, env, stdio: ['ignore', 'inherit', 'inherit'], detached: true});
  try {
    process.exitCode = await childExit(child);
  } finally {
    await stopGroup(child.pid);
    await writeFile(join(evidence, 'desktop-check.json'), JSON.stringify(await checkDesktop(before), null, 2));
  }
  console.log(`Visual audit evidence: ${evidence}`);
  process.exit();
}

// ---------------------------------------------------------------------------------------------
// Isolated session: guarded display, owned app process, cropped screenshots.
// ---------------------------------------------------------------------------------------------

assert.match(process.env.DISPLAY ?? '', /^:(9\d|[1-9]\d{2,})(\.\d+)?$/);
assert.notEqual(process.env.DISPLAY, process.env.DESEGNOS_DESKTOP_DISPLAY);
assert.equal(process.env.GDK_BACKEND, 'x11');
assert.equal(process.env.WAYLAND_DISPLAY, undefined);

const evidence = process.env.GPUI_VISUAL_EVIDENCE;
const shots = process.env.GPUI_VISUAL_SHOTS;
const binary = join(root, 'target/debug/desegnos-gpui');
const native = join(root, 'target/debug/desegnos');
await mkdir(shots, {recursive: true});
const log = createWriteStream(join(evidence, 'gpui.log'));

// The window is 1380x900 (see the editor's fixed startup size); the virtual screen is 1600x1100.
const WINDOW = {width: 1380, height: 900};
const captured = [];
const skipped = [];

// Layout constants mirrored from crates/desegnos-ui/src/theme.rs and app/start.rs, so a restyled
// dock does not move these clicks. Only the app window's own chrome is described here.
const APP_BAR = 44;
const SPACE = {2: 4, 3: 6, 4: 8, 5: 12, 6: 16, 8: 32, 9: 48};
const START_RAIL = 196;
const HOME_PAD = SPACE[9];
const TILE_GAP = SPACE[6];
const TILE_COLUMNS = 5;
const TILE_W = (WINDOW.width - START_RAIL - HOME_PAD * 2 - TILE_GAP * (TILE_COLUMNS - 1)) / TILE_COLUMNS;
const TILE_PREVIEW = Math.round((TILE_W - 2 - SPACE[3] * 2) * 2 / 3 + SPACE[3] * 2);
const HOME_HEADING_LINE = 24;
const TILE_TOP = APP_BAR + SPACE[8] + HOME_HEADING_LINE + SPACE[5];
// The tile label bar: 6px padding either side, a 13px/1.45 line, and the 1px top border.
const TILE_LABEL = SPACE[3] * 2 + 13 + 1;
const TILE_LABEL_CENTRE = TILE_TOP + TILE_PREVIEW + TILE_LABEL / 2;
const tileCentre = index => START_RAIL + HOME_PAD + index * (TILE_W + TILE_GAP) + TILE_W / 2;
// The command palette is centred at the top; its first result row sits under the search field.
const PALETTE_ROW = {x: 690, y: 100, step: 29};
// Panels float at right: 12, top: 52, width: 520; their shared header Close sits at the right.
const PANEL = {close: {x: 1331, y: 71}, text: {x: 1100, y: 192}, action: {x: 1108, y: 226}};
const PROPERTIES = {x: 1240, y: 300};          // middle of the Properties dock body (scroll target)
const TEXT_FIELD = {x: 1260, y: 408};          // text layer's multiline "Text" field
const FILL_FIELD = {x: 1212, y: 220};          // fill row once the properties body is scrolled to the end
const BOUNDARY_LABEL = {x: 90, y: 49};       // the label above the first page boundary
const SECOND_PAGE_ROW = {x: 1200, y: 713};       // Page 2, the first Layers row with the tree scrolled to the top
const SIZES_PLUS = {x: 1338, y: 375};         // Sizes header's "Add a linked size"
const ADD_PHONE = {x: 1150, y: 402};           // "Add phone size" with the boundary panel at the end
const GRID_BUTTON = {x: 1242, y: 888};         // status bar's "8 px grid" button
const HISTORY_BUTTON = {x: 966, y: 22};        // app bar clock, with the Preview button present
const DOCK_CLOSE = {x: 1361, y: 60};           // dock section's close cross
const LAYERS = {boundary: {x: 1200, y: 739}, top: {x: 1200, y: 768}};
// The save dialog's name field and submit button, as the native editor smoke test drives them.
const SAVE = {name: {x: WINDOW.width / 2, y: WINDOW.height / 2 - 36}, submit: {x: WINDOW.width / 2 + 76, y: WINDOW.height / 2 + 86}};
const RECENT_ROW = {x: 300, y: 392};

// Canvas points, all inside the first page boundary (300,180)-(900,620).
const PAGE = {from: {x: 74, y: 59}, to: {x: 554, y: 483}};
const PAGE_TWO = {from: {x: 810, y: 60}, to: {x: 1090, y: 204}};
const RECT = {from: {x: 114, y: 290}, to: {x: 374, y: 360}};
const ELLIPSE = {from: {x: 404, y: 124}, to: {x: 522, y: 220}};
const LINE = {from: {x: 404, y: 292}, to: {x: 522, y: 324}};
const TEXT_POINT = {x: 124, y: 413};
const REQUEST_AREA = {from: {x: 396, y: 111}, to: {x: 532, y: 227}};
const MOVE = {from: {x: 170, y: 425}, to: {x: 230, y: 445}};
const SECOND_RECT = {from: {x: 114, y: 129}, to: {x: 274, y: 209}};
const DRAW_RECT_BUTTON = {x: 890, y: 110};     // request panel's "Draw rectangle" shape button
const PASTE_INDEPENDENT = {x: 1108, y: 146};   // paste panel's second choice
const REQUEST_LABEL = {x: 430, y: 102};        // queued request area's label, above REQUEST_AREA

let app = spawn(binary, [], {
  cwd: root,
  env: {...process.env, DESEGNOS_NATIVE_BINARY: native},
  stdio: ['ignore', 'pipe', 'pipe'],
});
app.stdout.pipe(log);
app.stderr.pipe(log);
let appPid = app.pid;
let window = null;

function assertRunning() {
  assert.equal(app.exitCode, null, `The GPUI editor exited (${app.exitCode}); see ${join(evidence, 'gpui.log')}`);
  assert.equal(app.signalCode, null, 'The GPUI editor was killed');
}

const input = request => new Promise((resolve, reject) => {
  const helper = spawn('python3', [join(root, 'tests/native/x11-input.py')],
    {env: process.env, stdio: ['pipe', 'pipe', 'pipe']});
  let output = '';
  let error = '';
  helper.stdout.on('data', chunk => output += chunk);
  helper.stderr.on('data', chunk => error += chunk);
  helper.on('error', reject);
  helper.on('close', code => code ? reject(Error(error.trim())) : resolve(JSON.parse(output)));
  helper.stdin.end(JSON.stringify({pid: appPid, ...request}));
});

const inspect = async () => {
  const state = await input({action: 'inspect'});
  window = state.window;
  return state;
};

// Physically drive the app and wait until its window is ours.
async function waitForWindow() {
  const deadline = Date.now() + 30000;
  let state;
  while (!state && Date.now() < deadline) {
    assertRunning();
    try { state = await inspect(); } catch { await delay(200); }
  }
  assert.ok(state, 'The GPUI editor did not open a native window');
  return state;
}

const click = (x, y, extra = {}) => input({action: 'click', point: {x: window.x + x, y: window.y + y}, ...extra});
const key = (name, modifiers = []) => input({action: 'key', key: name, modifiers});
const type = (text, modifiers = []) => input({action: 'text', text, modifiers});
const drag = ({from, to}, extra = {}) => input({
  action: 'drag',
  from: {x: window.x + from.x, y: window.y + from.y},
  to: {x: window.x + to.x, y: window.y + to.y},
  ...extra,
});
const wheel = (x, y, count = 20) => input({
  action: 'wheel', point: {x: window.x + x, y: window.y + y}, direction: 'down', count,
});

// The screenshot is cropped to the app window: (left, top, right, bottom) in screen pixels.
const chunk = (name, path) => new Promise((resolve, reject) => {
  const right = window.x + WINDOW.width;
  const bottom = window.y + WINDOW.height;
  const child = spawn('python3', ['-c',
    'import os,sys; from PIL import ImageGrab; im=ImageGrab.grab(xdisplay=os.environ["DISPLAY"]); ' +
    'im.crop(tuple(int(v) for v in sys.argv[3:7])).save(sys.argv[1])',
    path, name, String(window.x), String(window.y), String(right), String(bottom)],
  {env: process.env, stdio: ['ignore', 'ignore', 'pipe']});
  let error = '';
  child.stderr.on('data', value => error += value);
  child.on('error', reject);
  child.on('close', code => code ? reject(Error(error || `screenshot exited ${code}`)) : resolve());
});

const shot = name => chunk(name, join(shots, name));

// Read the latest autosaved settings from the private untitled project databases. The app commits
// these asynchronously, so the request states below wait for the queued request instead of
// assuming that a fixed delay has elapsed.
async function readUntitledRequests() {
  const script = `import sqlite3,json,sys,glob,os
out=[]
for path in glob.glob(os.path.join(sys.argv[1],'**','*.desegnos'),recursive=True):
    try:
        c=sqlite3.connect('file:'+path+'?mode=ro',uri=True)
        row=c.execute('select manifest from versions order by id desc limit 1').fetchone()
        if not row: continue
        digest=json.loads(row[0]).get('settings')
        if not digest: continue
        blob=c.execute('select bytes from blobs where hash=?',(digest,)).fetchone()
        if not blob: continue
        settings=json.loads(blob[0])
        if 'requests' in settings: out.append({'path':path,'requests':settings['requests']})
    except Exception as error:
        print(json.dumps({'path':path,'error':str(error)}),file=sys.stderr)
print(json.dumps(out))`;
  const {stdout} = await exec('python3', ['-c', script, join(process.env.DESEGNOS_DATA_DIR, 'untitled')],
    {maxBuffer: 16 * 1024 * 1024});
  return JSON.parse(stdout || '[]');
}

async function waitForRequest(text, predicate, label) {
  const deadline = Date.now() + 15000;
  let seen = [];
  let lastError = null;
  while (Date.now() < deadline) {
    assertRunning();
    try {
      const projects = await readUntitledRequests();
      seen = projects.flatMap(project => Array.isArray(project.requests) ? project.requests : []);
      const match = seen.find(request => request.text === text && predicate(request));
      if (match) return match;
      lastError = null;
    } catch (error) {
      // A read-only snapshot can race the autosave commit; retry until the bounded deadline.
      lastError = error;
    }
    await delay(250);
  }
  throw Error(`${label}: request ${JSON.stringify(text)} was not persisted` +
    (lastError ? ` (${lastError.message})` : ` (saw ${JSON.stringify(seen.map(request => request.text))})`));
}

async function readProjectSettings(path) {
  const script = `import sqlite3,json,sys
c=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)
row=c.execute('select manifest from versions order by id desc limit 1').fetchone()
if not row: print('{}')
else:
    digest=json.loads(row[0]).get('settings')
    blob=c.execute('select bytes from blobs where hash=?',(digest,)).fetchone() if digest else None
    print(json.dumps(json.loads(blob[0])) if blob else '{}')`;
  const {stdout} = await exec('python3', ['-c', script, path]);
  return JSON.parse(stdout || '{}');
}

async function waitForSavedProject(file, expectedName) {
  const directory = join(evidence, 'projects');
  const deadline = Date.now() + 20000;
  let listing = [];
  let lastError = null;
  while (Date.now() < deadline) {
    assertRunning();
    listing = await readdir(directory, {recursive: true}).catch(() => []);
    const match = listing.find(candidate => candidate === file || candidate.endsWith(`/${file}`));
    if (match) {
      const path = join(directory, match);
      const info = await stat(path);
      if (info.isFile() && info.size > 0) {
        try {
          const settings = await readProjectSettings(path);
          assert.equal(settings.name, expectedName, `Saved project ${file} has the wrong name`);
          return path;
        } catch (error) {
          // The project file appears just before its first committed version is readable.
          lastError = error;
        }
      }
    }
    await delay(250);
  }
  throw Error(`Save did not produce a committed ${file} in ${directory}` +
    (lastError ? ` (${lastError.message})` : ` (saw ${JSON.stringify(listing)})`));
}

async function waitForTitle(title, label) {
  const deadline = Date.now() + 8000;
  let seen = '';
  while (Date.now() < deadline) {
    assertRunning();
    try { seen = (await inspect()).window?.title ?? ''; } catch { seen = ''; }
    if (title instanceof RegExp ? title.test(seen) : seen === title) return seen;
    await delay(150);
  }
  throw Error(`${label}: expected window title ${title}, saw ${JSON.stringify(seen)}`);
}

const debugShot = async label => {
  try { await chunk(label, join(evidence, `${label}.png`)); } catch {}
};

// Run one React smoke state: act, settle, capture the cropped window, then move on.
async function step(file, action, after) {
  try {
    // Diagnosis aid: DESEGNOS_ABORT_AT=12 aborts the app before that step so a core dump shows where it is.
    if (process.env.DESEGNOS_ABORT_AT && file.startsWith(process.env.DESEGNOS_ABORT_AT)) {
      process.kill(app.pid, 'SIGABRT');
      await delay(4000);
      process.exit(3);
    }
    await action();
    await delay(350);
    await shot(file);
    if (after) await after();
    captured.push(file);
    console.log(`CAPTURED ${file}`);
  } catch (error) {
    skipped.push({file, reason: error.message});
    console.error(`SKIPPED ${file}: ${error.message}`);
    await debugShot(file.replace(/\.png$/, ''));
  }
}

// Clear keyboard focus from a text field by clicking an empty part of the canvas.
const clickAway = () => click(400, 700);

async function palette(query, row = 0) {
  await type('/', ['Control']);
  await delay(450);
  if (query) {
    await type(query);
    await delay(450);
  }
  // Enter runs the highlighted first match; only later rows need a click.
  if (row === 0) await key('Return');
  else await click(PALETTE_ROW.x, PALETTE_ROW.y + PALETTE_ROW.step * row);
  await delay(700);
}

// Return to Home through the shortcut, then come back to the active canvas through the palette
// (the app bar's tabs can overflow once several templates are open).
const goHome = async () => {
  await clickAway();
  await delay(250);
  await key('N', ['Control']);
  await delay(1500);
};
const backToCanvas = async () => {
  await palette('Back to canvas');
  await delay(1500);
};

try {
  await waitForWindow();
  await delay(2000);

  await step('01-Click-Blank-canvas-on-the-start-page.png', async () => {
    await click(tileCentre(0), TILE_LABEL_CENTRE);
    await delay(1600);
  });

  await step('02-Create-every-start-page-template-and-return-Home.png', async () => {
    // Step 1 left the editor open; the template tiles are on Home.
    await key('N', ['Control']);
    await delay(1200);
    for (let index = 1; index <= 4; index++) {
      await click(tileCentre(index), TILE_LABEL_CENTRE);
      await delay(1400);
      await key('N', ['Control']);
      await delay(1200);
    }
  });

  await step('03-Click-Blank-canvas-again-for-drawing.png', async () => {
    await click(tileCentre(0), TILE_LABEL_CENTRE);
    await delay(1600);
  });

  await step('04-The-tool-strip-lists-tools-in-workflow-order.png', async () => {
    await clickAway();
    await delay(400);
  });

  await step('05-Draw-a-Page-boundary-by-clicking-the-Boundary-button-and-its.png', async () => {
    await type('b');
    await delay(200);
    await drag(PAGE);
    await delay(1200);
  });

  await step('06-Draw-another-Page-boundary-from-the-unified-Boundary-flyout.png', async () => {
    await type('b');
    await delay(200);
    await drag(PAGE_TWO);
    await delay(1200);
  });

  await step('07-Draw-a-rectangle-by-clicking-the-Rectangle-button.png', async () => {
    await type('r');
    await delay(200);
    await drag(RECT);
    await delay(1000);
  });

  await step('08-Ctrl-Z-undoes-the-rectangle-and-Shift-Ctrl-Z-redoes-it.png', async () => {
    await key('Z', ['Control']);
    await delay(450);
    await key('Z', ['Control', 'Shift']);
    await delay(600);
  });

  await step('09-Draw-an-ellipse-by-clicking-the-Ellipse-button.png', async () => {
    await type('o');
    await delay(200);
    await drag(ELLIPSE);
    await delay(900);
  });

  await step('10-Draw-a-line-by-clicking-the-Line-button.png', async () => {
    await type('l');
    await delay(200);
    await drag(LINE);
    await delay(900);
  });

  await step('11-Type-text-by-clicking-the-Text-button-inside-the-boundary.png', async () => {
    await type('t');
    await delay(200);
    await click(TEXT_POINT.x, TEXT_POINT.y);
    await delay(800);
    await type('Smoke text');
    await delay(250);
    // Escape commits the typed text; Enter would add a new line.
    await key('Escape');
    await delay(700);
  });

  await step('12-Request-picks-two-layers-takes-typed-text-and-queues-a-pendi.png', async () => {
    await type('f');
    await delay(250);
    await click(244, 324);
    await delay(400);
    await click(MOVE.from.x, MOVE.from.y, {modifiers: ['Shift']});
    await delay(600);
    await type('Make these two layers one card');
    await delay(300);
    await key('Return');
    // The queued request must be autosaved with both selected layers before the capture.
    await waitForRequest('Make these two layers one card',
      request => request.targets.length >= 2, 'State 12');
  });

  await step('13-A-request-rectangle-drawn-over-a-layer-targets-it.png', async () => {
    await type('f');
    await delay(250);
    await drag(REQUEST_AREA);
    await delay(800);
    await type('Turn this ellipse into a badge');
    await delay(300);
    await key('Return');
    // Wait for the autosaved request with its rectangular target, then select its queued marker
    // as the React capture does so the shot shows the request rather than an unsubmitted draft.
    await waitForRequest('Turn this ellipse into a badge',
      request => request.targets.length >= 1 && request.area?.shape?.kind === 'rect', 'State 13');
    await delay(500);
    await click(REQUEST_LABEL.x, REQUEST_LABEL.y);
    await delay(700);
  });

  await step('14-Select-the-text-layer-by-clicking-the-Select-button-and-move.png', async () => {
    await type('v');
    await delay(250);
    await click(MOVE.from.x, MOVE.from.y);
    await delay(450);
    await drag(MOVE);
    await delay(800);
  });

  await step('15-Change-the-selected-layer-fill-in-Properties.png', async () => {
    await wheel(PROPERTIES.x, PROPERTIES.y, 9);
    await delay(500);
    await click(FILL_FIELD.x, FILL_FIELD.y);
    await delay(300);
    await key('A', ['Control']);
    await type('#ff0000');
    await delay(200);
    await key('Return');
    // The canvas rasteriser catches up a moment after the style change.
    await delay(2600);
  });

  await step('16-A-new-rectangle-starts-with-the-last-picked-fill.png', async () => {
    await clickAway();
    await delay(300);
    await type('r');
    await delay(200);
    await drag(SECOND_RECT);
    await delay(900);
    // The React state undoes this probe rectangle before its shot.
    await key('Z', ['Control']);
    await delay(500);
  });

  await step('17-Select-both-layers-group-and-ungroup-them.png', async () => {
    await type('v');
    await delay(200);
    await key('A', ['Control']);
    await delay(500);
    await type('g', ['Control']);
    await delay(800);
    await type('g', ['Control', 'Shift']);
    await delay(800);
  });

  await step('18-Copy-and-paste-through-the-paste-choice.png', async () => {
    await type('v');
    await delay(200);
    await key('A', ['Control']);
    await delay(300);
    await key('C', ['Control']);
    await delay(300);
    await key('V', ['Control', 'Shift']);
    await delay(900);
    await key('Return');
    await delay(1000);
  });

  await step('19-Add-a-Phone-size-to-the-boundary.png', async () => {
    await click(BOUNDARY_LABEL.x, BOUNDARY_LABEL.y);
    await delay(800);
    await wheel(PROPERTIES.x, PROPERTIES.y, 20);
    await delay(600);
    await click(SIZES_PLUS.x, SIZES_PLUS.y);
    await delay(600);
    await wheel(PROPERTIES.x, PROPERTIES.y, 20);
    await delay(500);
    await click(ADD_PHONE.x, ADD_PHONE.y);
    await delay(1600);
  });

  await step('20-Delete-removes-a-selected-layer-from-Layers.png', async () => {
    await click(LAYERS.top.x, LAYERS.top.y);
    await delay(500);
    await key('Delete');
    await delay(1300);
  });

  await step('21-Delete-removes-a-selected-boundary-from-Layers.png', async () => {
    // The linked Phone size covers the second page on the canvas, so pick its Layers row.
    await input({action: 'wheel', point: {x: window.x + LAYERS.top.x, y: window.y + LAYERS.top.y}, direction: 'up', count: 20});
    await delay(400);
    await click(SECOND_PAGE_ROW.x, SECOND_PAGE_ROW.y);
    await delay(500);
    await key('Delete');
    await delay(1300);
  });

  await step('22-Export-open.png', async () => {
    await type('e', ['Control']);
    await delay(1300);
  });

  await step('23-Surface-sweep-Export.png', async () => {
    await click(DOCK_CLOSE.x, DOCK_CLOSE.y);
    await delay(600);
    await type('e', ['Control']);
    await delay(1100);
  }, async () => {
    await click(DOCK_CLOSE.x, DOCK_CLOSE.y);
    await delay(500);
  });

  await step('24-History-open.png', async () => {
    await click(HISTORY_BUTTON.x, HISTORY_BUTTON.y);
    await delay(1300);
  });

  await step('25-Surface-sweep-History.png', async () => {
    await click(DOCK_CLOSE.x, DOCK_CLOSE.y);
    await delay(600);
    await click(HISTORY_BUTTON.x, HISTORY_BUTTON.y);
    await delay(1100);
  }, async () => {
    await click(DOCK_CLOSE.x, DOCK_CLOSE.y);
    await delay(500);
  });

  await step('26-Preview-open.png', async () => {
    await key('Return', ['Control']);
    await delay(3200);
  });

  await step('27-Surface-sweep-Preview.png', async () => {
    await key('Escape');
    await delay(900);
    await key('Return', ['Control']);
    await delay(3200);
  }, async () => {
    await key('Escape');
    await delay(900);
  });

  await step('28-Command-palette-open.png', async () => {
    await key('Escape');
    await delay(600);
    await type('/', ['Control']);
    await delay(900);
  });

  await step('29-Surface-sweep-Command-palette.png', async () => {
    // The palette's search field swallows Escape, so leave it by running a harmless command.
    await type('Keyboard shortcuts');
    await delay(600);
    await click(PALETTE_ROW.x, PALETTE_ROW.y);
    await delay(900);
    await key('Escape');
    await delay(500);
    await type('/', ['Control']);
    await delay(900);
  });

  await step('30-Keyboard-shortcuts-open.png', async () => {
    await type('Keyboard shortcuts');
    await delay(500);
    await click(PALETTE_ROW.x, PALETTE_ROW.y);
    await delay(1000);
  });

  await step('31-Surface-sweep-Keyboard-shortcuts.png', async () => {
    await key('Escape');
    await delay(600);
    await key('F1');
    await delay(1000);
  });

  await step('32-AI-settings-open.png', async () => {
    await key('Escape');
    await delay(600);
    await palette('AI settings');
    await delay(1500);
  });

  await step('33-Surface-sweep-AI-settings.png', async () => {
    await key('Escape');
    await delay(600);
    await palette('AI settings');
    await delay(1200);
  });

  await step('34-Project-brief-open.png', async () => {
    await key('Escape');
    await delay(600);
    await palette('Project brief');
    await delay(1300);
  });

  await step('35-Surface-sweep-Project-brief.png', async () => {
    await key('Escape');
    await delay(600);
    await palette('Project brief');
    await delay(1100);
  });

  await step('36-Grid-settings-open.png', async () => {
    await key('Escape');
    await delay(600);
    await click(GRID_BUTTON.x, GRID_BUTTON.y);
    await delay(1000);
  });

  await step('37-Surface-sweep-Grid-settings.png', async () => {
    await key('Escape');
    await delay(600);
    await click(GRID_BUTTON.x, GRID_BUTTON.y);
    await delay(900);
  });

  await step('38-Surface-sweep-Keyboard-shortcuts-on-Home.png', async () => {
    await key('Escape');
    await delay(500);
    await goHome();
    await key('F1');
    await delay(1000);
  }, async () => {
    // Return to the drawing's canvas through Home's Back to canvas command, then frame the page
    // again so the saved view (and its reopened state) shows the work.
    await key('Escape');
    await delay(600);
    await backToCanvas();
    await palette('Fit all boundaries');
    await delay(900);
  });

  await step('39-Ctrl-S-saves-the-project-into-a-temporary-file.png', async () => {
    await key('S', ['Control']);
    await delay(900);
    await click(SAVE.name.x, SAVE.name.y);
    await delay(300);
    await key('A', ['Control']);
    await type('Smoke canvas');
    await delay(300);
    await click(SAVE.submit.x, SAVE.submit.y);
    // Only capture after the actual project file has landed in the evidence folder.
    await waitForSavedProject('Smoke canvas.desegnos', 'Smoke canvas');
    await delay(1200);
  });

  await step('40-Reopen-the-saved-project-from-Home.png', async () => {
    await goHome();
    // Home must be on screen before the recent row click, otherwise the click lands on the
    // previous surface (the save dialog in the failed runs).
    await waitForTitle('Desegnos', 'State 40 did not reach Home');
    await click(RECENT_ROW.x, RECENT_ROW.y);
    await waitForTitle(/Smoke canvas/, 'State 40 did not reopen the saved project');
    await delay(2000);
  });

  await step('41-Closed-surfaces-stay-closed-after-relaunch.png', async () => {
    await input({action: 'close'});
    await delay(900);
    // The template projects from step 2 are still open; keep them for recovery instead of
    // saving every untitled project on the way out.
    if (app.exitCode === null) {
      await click(688, 481);
      await delay(400);
    }
    assert.equal(await Promise.race([
      childExit(app),
      delay(8000).then(() => { throw Error('The editor did not close cleanly'); }),
    ]), 0, 'The editor did not exit with status 0');
    app = spawn(binary, [], {
      cwd: root,
      env: {...process.env, DESEGNOS_NATIVE_BINARY: native},
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    app.stdout.pipe(log);
    app.stderr.pipe(log);
    appPid = app.pid;
    await waitForWindow();
    await delay(2600);
  });

  await input({action: 'close'});
  await delay(200);
} catch (error) {
  console.error(error.stack ?? error.message);
  process.exitCode = 1;
  await debugShot('fatal');
} finally {
  if (app.exitCode === null) {
    app.kill('SIGTERM');
    await childExit(app);
  }
  log.end();
  await writeFile(join(evidence, 'result.json'), JSON.stringify({
    window: WINDOW,
    theme: THEME,
    captured,
    skipped,
    shots,
  }, null, 2));
  console.log(`\n${captured.length}/${captured.length + skipped.length} states captured into ${shots}`);
  if (skipped.length) {
    console.log('Skipped states:');
    for (const item of skipped) console.log(`  ${item.file}: ${item.reason}`);
    process.exitCode = 1;
  }
}
