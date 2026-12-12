"""Native integration test for a staged CEF OSR worker; needs no desktop or user project."""

import json
import os
from pathlib import Path
import queue
import re
import subprocess
import sys
import tempfile
import threading
import time

EDITOR = "desegnos-canvas://editor/__editor_canvas__"
CSP = (
    "default-src 'none'; style-src desegnos-canvas: 'unsafe-inline'; "
    "script-src desegnos-canvas: 'unsafe-inline'; img-src desegnos-canvas: data: blob:; "
    "font-src desegnos-canvas: data:; frame-src desegnos-canvas:; "
    "form-action 'none'; base-uri 'none'"
)
HOST = """<!doctype html>
<link rel="stylesheet" href="/editor.css">
<div id="animated"></div><iframe src="/inside.html"></iframe>
<script>
window.placeCanvas = (x, y, w, h, scale) => {
  document.documentElement.style.background = scale === 1 ? '#11cc55' : '#7733aa';
};
addEventListener('load',()=>window.ipc.postMessage('ready:'+devicePixelRatio+':'+matchMedia('(prefers-color-scheme: dark)').matches),{once:true});
addEventListener('mousedown',e=>window.ipc.postMessage('click:'+e.clientX+':'+e.clientY));
addEventListener('wheel',e=>window.ipc.postMessage('wheel:'+e.deltaY));
addEventListener('keydown',e=>window.ipc.postMessage('key:'+e.keyCode));
</script>
"""
INSIDE = """<!doctype html><p>Same-origin page</p>
<style>
p { animation: move 4s linear infinite }
@keyframes move { to { transform: translateX(100px) } }
</style>
<script>
const p = document.querySelector('p');
window.motion = p.animate([{opacity: 0.2}, {opacity: 0.8}], {
  duration:4000, iterations:Infinity,
});
window.frames = 0;
requestAnimationFrame(function tick() {
  ++window.frames;
  requestAnimationFrame(tick);
});
</script>
"""
CSS = """
html{background:#336699}
#animated{background:red;width:24px;height:24px;position:absolute;left:0;animation:m .5s linear infinite}
iframe{position:absolute;left:40px;top:80px;width:20px;height:20px}
@keyframes m{to{left:96px}}
@media(prefers-color-scheme:dark){html{background:#aa1144}}
"""


class Worker:
    def __init__(self, exe, root, env):
        self.events = queue.Queue()
        self.stderr = root / "stderr.log"
        self.start = time.monotonic()
        with self.stderr.open("wb") as log:
            self.process = subprocess.Popen(
                [exe], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log
            )
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        try:
            while raw := self.process.stdout.readline():
                event = json.loads(raw)
                event["pixels"] = self.process.stdout.read(event.get("bytes", 0))
                self.events.put(event)
        except Exception as error:
            self.events.put({"event": "error", "message": repr(error)})
        finally:
            self.events.put({"event": "eof"})

    def send(self, cmd, **payload):
        line = json.dumps({"cmd": cmd, **payload}).encode("utf-8") + b"\n"
        self.process.stdin.write(line)
        self.process.stdin.flush()

    def wait(self, predicate, timeout=10):
        deadline = time.monotonic() + timeout
        while True:
            try:
                event = self.events.get(timeout=max(0, deadline - time.monotonic()))
            except queue.Empty as error:
                raise AssertionError("Timed out: " + self.log()) from error
            if event["event"] in ("error", "eof"):
                raise AssertionError(f"CEF reported {event}: {self.log()}")
            if predicate(event):
                return event

    def ipc(self, message):
        self.wait(lambda event: event.get("message") == message)

    def log(self):
        return self.stderr.read_text(errors="replace")

    def finish(self, *, eof=False):
        if eof:
            self.process.stdin.close()
        else:
            self.send("close")
        assert self.process.wait(timeout=10) == 0, self.log()
        assert not re.search(r"stack smashing|CEF renderer terminated|check failed|\bFATAL\b",
                             self.log(), re.IGNORECASE), self.log()

    def close(self):
        if self.process.poll() is None:
            self.process.stdin.close()
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.process.terminate()
                self.process.wait(timeout=5)


def exercise(exe, root, env):
    files = {
        "/__editor_canvas__": ("host.html", "text/html; charset=utf-8", HOST),
        "/editor.css": ("editor.css", "text/css; charset=utf-8", CSS),
        "/inside.html": ("inside.html", "text/html; charset=utf-8", INSIDE),
    }
    manifest = {}
    for route, (name, mime, body) in files.items():
        (root / name).write_text(body, encoding="utf-8")
        manifest[route] = {"file": name, "mime": mime}
    worker = Worker(exe, root, env)
    try:
        worker.send("init", root=str(root), csp=CSP, width=128, height=128, scale=1.0, dark=True, active=False)
        worker.wait(lambda event: event["event"] == "ready")
        startup_ms = (time.monotonic() - worker.start) * 1000
        worker.send("files", files=manifest)
        worker.send("load", url=EDITOR)
        worker.ipc("ready:1:true")
        worker.send("script", source="""window.ipc.postMessage(
            document.querySelector('iframe').contentDocument.querySelector('p').textContent)""")
        worker.ipc("Same-origin page")
        worker.send("script", source="""addEventListener('securitypolicyviolation', e =>
            window.ipc.postMessage('csp:'+e.violatedDirective), {once:true});
            document.body.append(Object.assign(new Image(), {src:'https://csp-check.invalid/a.png'}))""")
        worker.ipc("csp:img-src")

        def playback(label):
            worker.send("script", source=f"""(() => {{
              const child = document.querySelector('iframe').contentWindow;
              const css = child.document.querySelector('p').getAnimations()
                .find(animation => animation instanceof child.CSSAnimation);
              window.ipc.postMessage({json.dumps(label + ":")} + JSON.stringify([
                child.document.hidden, child.frames, css?.currentTime, child.motion.currentTime
              ]));
            }})()""")
            message = worker.wait(
                lambda event: event.get("message", "").startswith(label + ":")
            )["message"]
            return json.loads(message.split(":", 1)[1])

        hidden_start = playback("inactive-at-start")
        assert hidden_start[0] and hidden_start[1] == 0, hidden_start
        worker.send("activation", active=True)
        paints = []
        start = time.monotonic()
        for _ in range(12):
            event = worker.wait(lambda event: event["event"] == "paint")
            assert (event["width"], event["height"]) == (128, 128)
            assert event["bytes"] == len(event["pixels"])
            assert event["bytes"] == sum(4 * w * h for _, _, w, h in event["rects"])
            assert not paints or paints[-1]["serial"] < event["serial"]
            paints.append(event)
        assert any(p["bytes"] < 128 * 128 * 4 for p in paints), "No dirty-rect paint"
        capture_ms = (time.monotonic() - start) * 1000

        running = playback("running")
        assert running[0] is False and running[1] > 0, running
        assert all(0 <= value < 1000 for value in running[2:]), running
        worker.send("activation", active=False)
        time.sleep(0.18)
        paused = playback("paused")
        assert paused[0] is True, paused
        stop = time.monotonic() + 0.65
        while (remaining := stop - time.monotonic()) > 0:
            try:
                event = worker.events.get(timeout=remaining)
            except queue.Empty:
                break
            assert event["event"] not in ("paint", "error", "eof"), event["event"]
        later = playback("still-paused")
        assert later == paused, (paused, later)
        worker.send("activation", active=True)
        worker.wait(lambda event: event["event"] == "paint")
        deadline = time.monotonic() + 2
        while True:
            resumed = playback("resumed")
            if resumed[0] is False and resumed[1] > paused[1] and resumed[2] > paused[2]:
                break
            assert time.monotonic() < deadline, (paused, resumed)
            time.sleep(0.02)
        for before, after in zip(paused[2:], resumed[2:]):
            assert 0 < after - before < 450, (paused, resumed)
        time.sleep(0.12)
        advancing = playback("advancing")
        assert advancing[1] > resumed[1], (resumed, advancing)
        assert all(after > before for before, after in zip(resumed[2:], advancing[2:])), (
            resumed, advancing
        )

        worker.send("focus", focused=True)
        worker.send("move", x=50, y=64)
        worker.send("button", x=50, y=64, button="left", up=False)
        worker.send("button", x=50, y=64, button="left", up=True)
        worker.ipc("click:50:64")
        worker.send("wheel", x=50, y=64, dx=0, dy=-32)
        worker.ipc("wheel:32")
        worker.send("key", kind="down", code=65)
        worker.send("key", kind="up", code=65)
        worker.ipc("key:65")

        def staged(generation, width, height, dpr, scale, pixels, bgra):
            worker.send("viewport", generation=generation, width=width, height=height,
                        scale=dpr, placement=[0, 0, 128, 96, scale])
            updated = worker.wait(lambda event: event.get("generation") == generation)
            assert (updated["width"], updated["height"]) == pixels
            assert updated["rects"] == [[0, 0, *pixels]]
            center = 4 * ((pixels[1] // 2) * pixels[0] + pixels[0] // 2)
            assert updated["pixels"][center:center+4] == bytes(bgra), "Paint contained stale placement"
        staged(41, 101, 77, 1.5, 1, (152, 116), (85, 204, 17, 255))
        # Same output size must still invalidate and publish the new placement.
        staged(42, 101, 77, 1.5, 1.25, (152, 116), (170, 51, 119, 255))
        staged(43, 128, 96, 2.0, 1, (256, 192), (85, 204, 17, 255))
        worker.send("script", source="window.ipc.postMessage('dpr:'+devicePixelRatio)")
        worker.ipc("dpr:2")

        worker.send("appearance", dark=False)
        worker.send("script", source="""setTimeout(()=>window.ipc.postMessage(
            'dark:'+matchMedia('(prefers-color-scheme: dark)').matches), 120)""")
        worker.ipc("dark:false")

        worker.finish()
        print(f"CEF OSR startup {startup_ms:.0f} ms; 12 animated paints in {capture_ms:.0f} ms.")
        print("Custom scheme/CSP, iframe, dirty rectangles, fenced resize, fractional HiDPI, input, theme, inactive startup, focus pause/resume and shutdown passed.")
    finally:
        worker.close()


def exercise_head_styles(exe, root, env, bridge):
    host = """<!doctype html>
    <style>html,body{margin:0} iframe{position:absolute;inset:0;border:0}</style>
    <iframe sandbox="allow-scripts"></iframe>
    <script src="/bridge.js"></script><script>
    addEventListener('message', event => {
      if (event.source === document.querySelector('iframe').contentWindow && event.data.probe) {
        window.ipc.postMessage(JSON.stringify(event.data.probe));
      }
    });
    startCanvasHost('head-style-ready', 'desegnos-canvas://editor/page.html', [0,0,128,128,1]);
    </script>"""
    body = """<body><div id="author"></div><div id="order"></div><div id="preview"></div>
    <div id="draft" data-d="draft"></div><div id="other"></div>
    <script>
    const original = document.querySelector('#author');
    let managed = [], steps = 0;
    addEventListener('message', event => {
      if (event.source !== parent || event.origin !== 'desegnos-canvas://editor') return;
      const {html, draft} = event.data;
      if (!Array.isArray(draft) && typeof html !== 'string') return;
      requestAnimationFrame(() => {
        if (Array.isArray(draft)) {
          managed = [...document.querySelectorAll('head style')].filter(node =>
            node.id.startsWith('desegnos-') || node.textContent.includes('[data-d="draft"]'));
        }
        parent.postMessage({probe: {
          steps: ++steps, original: original === document.querySelector('#author'),
          managed: managed.length, connected: managed.every(node => node.isConnected),
          foreignScript: Boolean(document.querySelector('#patched-script')),
        }}, 'desegnos-canvas://editor');
      });
    });
    </script></body>"""
    css = """html,body{margin:0;background:#012345}
    body div{position:absolute;top:8px;width:16px;height:16px;background:#181818}
    #author{left:8px} #order{left:30px;background:#1596cd}
    #preview{left:52px} #draft{left:74px;background:#ab5c10} #other{left:100px}"""

    def html(before="", after=""):
        return ("<!doctype html><html><head><link rel='stylesheet' href='other.css'>"
                + before + "<link rel='stylesheet' href='page.css'>" + after + "</head>"
                + body + "</html>")

    files = {
        "/__editor_canvas__": ("host.html", "text/html", host),
        "/bridge.js": ("bridge.js", "text/javascript", bridge),
        "/page.html": ("page.html", "text/html",
                       html().replace("<html>", '<script src="/bridge.js"></script><html>', 1)),
        "/page.css": ("page.css", "text/css", css),
        "/other.css": ("other.css", "text/css", "#other{background:#b8876f}"),
    }
    manifest = {}
    for route, (name, mime, contents) in files.items():
        (root / name).write_text(contents, encoding="utf-8")
        manifest[route] = {"file": name, "mime": mime}
    worker = Worker(exe, root, env)
    pixels = bytearray(128 * 128 * 4)
    ready = False

    def colors(*points):
        for x, y, rgb in points:
            offset = (y * 128 + x) * 4
            if pixels[offset:offset+4] != bytes.fromhex(rgb)[::-1] + b"\xff":
                return False
        return True

    def see(step, managed_count, *points):
        reported = step == 0

        def match(event):
            nonlocal ready, reported
            if event["event"] == "paint":
                start = 0
                for x, y, width, height in event["rects"]:
                    for row in range(y, y + height):
                        offset = (row * 128 + x) * 4
                        pixels[offset:offset+width*4] = event["pixels"][start:start+width*4]
                        start += width*4
            message = event.get("message", "")
            if message.startswith("{"):
                assert json.loads(message) == {
                    "steps": step, "original": True, "managed": managed_count,
                    "connected": True, "foreignScript": False,
                }, message
                reported = True
            elif message == "head-style-ready":
                assert not ready, "The iframe reloaded during a live patch"
                ready = True
            return ready and reported and colors(*points)

        try:
            worker.wait(match, timeout=5)
        except AssertionError as error:
            observed = []
            for x, y, _ in points:
                offset = (y * 128 + x) * 4
                observed.append((x, y, pixels[offset:offset+3][::-1].hex()))
            raise AssertionError(
                f"Head-style step {step}: expected pixels {points}; painted {observed}"
            ) from error

    def patch(before="", after="", next_css=None):
        worker.send("script", source=f"patchCanvas({json.dumps(next_css)},{json.dumps(html(before, after))},null,false,false)")

    try:
        worker.send("init", root=str(root), csp=CSP, width=128, height=128, scale=1, active=True)
        worker.wait(lambda event: event["event"] == "ready")
        worker.send("files", files=manifest)
        worker.send("load", url=EDITOR)
        see(0, 0, (12, 12, "181818"), (34, 12, "1596cd"))

        first = '<style>#author{background:#ac1923} #order{background:#bb2299}</style>'
        patch(first)
        # The author sheet is painted, but the later companion wins equal specificity.
        see(1, 0, (12, 12, "ac1923"), (34, 12, "1596cd"))

        worker.send("script", source=f"patchCanvas({json.dumps(css.replace('1596cd', 'f4892b'))},null,null,false,false)")
        worker.send("script", source="""overlayCanvas({
          preview_css:'#preview{background:#11cc55}',
          draft:[{id:'draft',dx:7,dy:24,width:null,height:null,order:null,matrix:null}],
        })""")
        managed_colors = [(57, 12, "11cc55"), (85, 36, "ab5c10"), (104, 12, "b8876f")]
        see(2, 3, (34, 12, "f4892b"), *managed_colors)
        patch(first.replace("ac1923", "913ad1"),
              '<style media="screen">#order{background:#31ac91}</style>'
              '<style media="print">#order{background:#ff0000}</style>'
              '<script id="patched-script">throw Error("unexpected")</script>',
              css.replace("1596cd", "2d430f"))
        see(3, 3, (12, 12, "913ad1"), (34, 12, "31ac91"), *managed_colors)
        patch()
        see(4, 3, (12, 12, "181818"), (34, 12, "2d430f"), *managed_colors)
        worker.finish(eof=True)
        print("Live CEF head styles added, updated and removed without reload; cascade and editor overlays preserved. EOF closed CEF normally.")
    finally:
        worker.close()


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: python3 test_worker.py <path to staged desegnos-cef-worker>")
    environment = dict(os.environ)
    environment["DESEGNOS_CEF_SOFTWARE"] = "1"
    for variable in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
        environment.pop(variable, None)
    with tempfile.TemporaryDirectory(prefix="desegnos-cef-smoke-") as temporary:
        exe = Path(sys.argv[1]).resolve()
        root = Path(temporary)
        exercise(exe, root, environment)
        head_styles = root / "head-styles"
        head_styles.mkdir()
        bridge = Path(__file__).resolve().parents[2] / "crates/desegnos-ui/src/app/canvas_pane.js"
        exercise_head_styles(exe, head_styles, environment, bridge.read_text(encoding="utf-8"))
