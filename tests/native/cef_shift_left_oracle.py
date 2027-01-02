"""Shift-left headless Chromium (CEF OSR) + production backend oracle (V6).

Drives the real compiled `desegnos --gpui-backend` JSON-RPC server and the real
bundled `desegnos-cef-worker` offscreen Chromium binary in isolated temporary
directories (never touching the user's live editor, desktop display, or profile).

Every suite mutates real documents through production backend RPC commands
(ZERO hand-written post-edit CSS) and verifies ACTUAL Chromium
`getBoundingClientRect()`, `getComputedStyle()`, live DOM/pointer state
activation, real `website-extractor.js` execution, and BGRA rendered pixels
across DES-340..347 and DES-351.

Usage:
    uv run python tests/native/cef_shift_left_oracle.py
"""

from __future__ import annotations

import base64
import json
import os
import queue
import re
import struct
import subprocess
import sys
import tempfile
import threading
import time
import uuid
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
IS_WIN = os.name == "nt"
DEFAULT_BACKEND = ROOT / "target" / "debug" / ("desegnos.exe" if IS_WIN else "desegnos")
DEFAULT_WORKER = ROOT / "target" / "debug" / "cef" / (
    "desegnos-cef-worker.exe" if IS_WIN else "desegnos-cef-worker"
)
EXTRACTOR_JS = ROOT / "crates" / "desegnos-ui" / "assets" / "website-extractor.js"

ORACLE_CSP = (
    "default-src 'none'; "
    "style-src desegnos-canvas: 'unsafe-inline'; "
    "script-src desegnos-canvas: 'unsafe-inline'; "
    "img-src desegnos-canvas: data: blob:; "
    "font-src desegnos-canvas: data:; "
    "frame-src desegnos-canvas:; "
    "form-action 'none'; base-uri 'none'"
)


def make_solid_png_data_uri(r: int, g: int, b: int, a: int = 255, w: int = 16, h: int = 16) -> str:
    def chunk(kind: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(kind + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", crc)

    raw_rows = b"".join(b"\x00" + bytes([r, g, b, a]) * w for _ in range(h))
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)
    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw_rows))
        + chunk(b"IEND", b"")
    )
    return "data:image/png;base64," + base64.b64encode(png).decode("ascii")


class BackendRpc:
    """Isolated headless `desegnos --gpui-backend` JSON-RPC driver."""

    def __init__(self, exe: Path, workdir: Path):
        self.serial = 0
        self.stderr_path = workdir / "backend-stderr.log"
        data_dir = workdir / "data"
        data_dir.mkdir(parents=True, exist_ok=True)
        env = os.environ.copy()
        env["DESEGNOS_DATA_DIR"] = str(data_dir)
        env["XDG_DATA_HOME"] = str(data_dir)
        env["XDG_CONFIG_HOME"] = str(data_dir)
        env["XDG_CACHE_HOME"] = str(data_dir)
        self._stderr = self.stderr_path.open("wb")
        self.proc = subprocess.Popen(
            [str(exe), "--gpui-backend"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self._stderr,
            text=True,
            encoding="utf-8",
            env=env,
        )

    def call_raw(self, rpc_command: str, /, **args) -> dict:
        self.serial += 1
        assert self.proc.stdin and self.proc.stdout
        self.proc.stdin.write(json.dumps({"id": self.serial, "command": rpc_command, "args": args}) + "\n")
        self.proc.stdin.flush()
        while True:
            line = self.proc.stdout.readline()
            if not line:
                raise RuntimeError(f"Backend exited unexpectedly on {rpc_command}: {self.stderr_log()}")
            msg = json.loads(line)
            if msg.get("id") == self.serial:
                return msg

    def call(self, rpc_command: str, /, **args):
        reply = self.call_raw(rpc_command, **args)
        if reply.get("error"):
            raise RuntimeError(f"{rpc_command} failed: {reply['error']}")
        return reply.get("value")

    def stderr_log(self) -> str:
        try:
            return self.stderr_path.read_text(errors="replace")
        except OSError:
            return ""

    def close(self):
        if self.proc.poll() is None:
            try:
                assert self.proc.stdin
                self.serial += 1
                self.proc.stdin.write(json.dumps({"id": self.serial, "command": "__quit"}) + "\n")
                self.proc.stdin.flush()
                self.proc.wait(timeout=10)
            except Exception:
                self.proc.terminate()
                self.proc.wait(timeout=5)
        self._stderr.close()


class CefWorker:
    """Isolated headless `desegnos-cef-worker` OSR Chromium driver with full frame buffer."""

    def __init__(self, exe: Path, root: Path, width: int = 800, height: int = 975):
        root.mkdir(parents=True, exist_ok=True)
        self.root = root
        self.width = width
        self.height = height
        self.framebuffer = bytearray(width * height * 4)
        self.paint_serial = 0
        self.events: queue.Queue[dict] = queue.Queue()
        self.stderr_path = root / "cef-stderr.log"
        env = os.environ.copy()
        for var in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            env.pop(var, None)
        env["TMPDIR"] = str(root)
        env["LIBGL_ALWAYS_SOFTWARE"] = "1"
        env["DESEGNOS_CEF_SOFTWARE"] = "1"
        self._stderr = self.stderr_path.open("wb")
        self.proc = subprocess.Popen(
            [str(exe)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self._stderr,
            env=env,
        )
        threading.Thread(target=self._reader, daemon=True).start()
        self.send(
            "init",
            root=str(root),
            csp=ORACLE_CSP,
            width=width,
            height=height,
            scale=1.0,
            dark=False,
            active=True,
            noFence=True,
            shm=False,
        )
        self.wait(lambda ev: ev.get("event") == "ready", timeout=20)

    def _reader(self):
        assert self.proc.stdout
        try:
            while raw := self.proc.stdout.readline():
                ev = json.loads(raw)
                nbytes = ev.get("bytes", 0)
                payload = self.proc.stdout.read(nbytes) if nbytes else b""
                if ev.get("event") == "ipc":
                    ev["message"] = payload.decode("utf-8", errors="replace")
                elif ev.get("event") == "paint":
                    ev["pixels"] = payload
                self.events.put(ev)
        except Exception as exc:
            self.events.put({"event": "error", "message": repr(exc)})
        finally:
            self.events.put({"event": "eof"})

    def _apply_paint(self, ev: dict):
        w, h = ev["width"], ev["height"]
        if (w, h) != (self.width, self.height):
            self.width, self.height = w, h
            self.framebuffer = bytearray(w * h * 4)
        pixels = ev["pixels"]
        offset = 0
        for rx, ry, rw, rh in ev.get("rects", [[0, 0, w, h]]):
            row_bytes = rw * 4
            for row in range(rh):
                dst = ((ry + row) * w + rx) * 4
                self.framebuffer[dst : dst + row_bytes] = pixels[offset : offset + row_bytes]
                offset += row_bytes
        self.paint_serial = ev.get("serial", self.paint_serial + 1)

    def send(self, cmd: str, **payload):
        assert self.proc.stdin
        self.proc.stdin.write((json.dumps({"cmd": cmd, **payload}) + "\n").encode("utf-8"))
        self.proc.stdin.flush()

    def wait(self, predicate, timeout: float = 15.0) -> dict:
        deadline = time.monotonic() + timeout
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise AssertionError("Timed out waiting for CEF event.\n" + self.stderr_log())
            try:
                ev = self.events.get(timeout=min(remaining, 0.25))
            except queue.Empty:
                continue
            if ev.get("event") == "paint":
                self._apply_paint(ev)
            if ev.get("event") in ("error", "eof"):
                raise AssertionError(f"CEF worker failed ({ev}):\n{self.stderr_log()}")
            if predicate(ev):
                return ev

    def load_page(self, files: dict[str, tuple[str, str, str]], entry_route: str = "/__editor_canvas__", tag: str = "loaded"):
        manifest = {}
        for route, (filename, mime, content) in files.items():
            (self.root / filename).write_text(content, encoding="utf-8")
            manifest[route] = {"file": filename, "mime": mime}
        self.send("files", files=manifest)
        self.send("load", url="desegnos-canvas://editor" + entry_route)
        self.wait(lambda ev: ev.get("event") == "ipc" and ev.get("message") == tag, timeout=15)

    def eval_json(self, js_expr: str, label: str = "eval") -> object:
        token = f"{label}:{uuid.uuid4().hex[:8]}:"
        src = f"(() => {{ const __v = ({js_expr}); window.ipc.postMessage({json.dumps(token)} + JSON.stringify(__v)); }})()"
        self.send("script", source=src)
        ev = self.wait(
            lambda ev: ev.get("event") == "ipc" and ev.get("message", "").startswith(token),
            timeout=15,
        )
        return json.loads(ev["message"][len(token) :])

    def flush_paint(self):
        token = f"raf:{uuid.uuid4().hex[:8]}"
        self.send(
            "script",
            source=f"""(() => {{
              document.documentElement.dataset.oracleTick = {json.dumps(token)};
              requestAnimationFrame(() => requestAnimationFrame(() => window.ipc.postMessage({json.dumps(token)})));
            }})()""",
        )
        self.wait(lambda ev: ev.get("event") == "ipc" and ev.get("message") == token, timeout=15)
        prev = self.paint_serial
        self.send(
            "script",
            source="""(() => {
              let dot = document.getElementById('__oracle_tick');
              if (!dot) {
                dot = document.createElement('div');
                dot.id = '__oracle_tick';
                dot.style.cssText = 'position:fixed;right:0;bottom:0;width:1px;height:1px;pointer-events:none;z-index:2147483647';
                document.body.appendChild(dot);
              }
              dot.style.background = dot.style.background === 'rgb(1, 2, 3)' ? 'rgb(2, 3, 4)' : 'rgb(1, 2, 3)';
            })()""",
        )
        self.wait(lambda ev: ev.get("event") == "paint" and ev.get("serial", 0) > prev, timeout=10)

    def pixel_rgb(self, x: int, y: int) -> tuple[int, int, int]:
        assert 0 <= x < self.width and 0 <= y < self.height, (x, y, self.width, self.height)
        idx = (y * self.width + x) * 4
        b, g, r, _a = self.framebuffer[idx : idx + 4]
        return (r, g, b)

    def stderr_log(self) -> str:
        try:
            return self.stderr_path.read_text(errors="replace")
        except OSError:
            return ""

    def close(self):
        if self.proc.poll() is None:
            try:
                self.send("close")
                self.proc.wait(timeout=10)
            except Exception:
                self.proc.terminate()
                self.proc.wait(timeout=5)
        self._stderr.close()
        log = self.stderr_log()
        assert not re.search(r"stack smashing|CEF renderer terminated|check failed|\bFATAL\b", log, re.IGNORECASE), log


def wrap_doc_html(html_body: str, css: str, ready_tag: str = "loaded") -> str:
    return (
        "<!doctype html><html><head><meta charset='utf-8'>"
        "<style>html,body{margin:0;padding:0;background:#ffffff;}"
        f"{css}</style></head><body>{html_body}"
        f"<script>addEventListener('load',()=>requestAnimationFrame(()=>window.ipc.postMessage({json.dumps(ready_tag)})),{{once:true}});</script>"
        "</body></html>"
    )


def edit_project(backend: BackendRpc, view: dict, command: dict) -> dict:
    reply = backend.call("edit_project", revision=view["project"]["revision"], command=command)
    if isinstance(reply, dict) and "project" in reply:
        return reply
    return backend.call("get_workspace")


def create_doc_boundary(backend: BackendRpc, view: dict, name: str, width: int, height: int, html: str, css: str):
    page_id = str(uuid.uuid4())
    size_id = str(uuid.uuid4())
    page = {
        "id": page_id,
        "name": name,
        "path": "/" + name.lower().replace(" ", "-"),
        "included": True,
        "output": "webpage",
        "background": "#ffffff",
        "sizes": [
            {
                "id": size_id,
                "label": "Desktop",
                "kind": "page",
                "x": 0,
                "y": 0,
                "width": width,
                "height": height,
                "elements": [],
                "code": {"html": html, "css": css, "js": ""},
            }
        ],
    }
    next_view = edit_project(
        backend,
        view,
        {"type": "create_boundary", "page": page, "moves": [], "reference": []},
    )
    return next_view, page_id, size_id


def get_size_code(view: dict, page_id: str, size_id: str) -> dict:
    for page in view["project"]["pages"]:
        if page["id"] == page_id:
            for size in page["sizes"]:
                if size["id"] == size_id:
                    return size["code"]
    raise KeyError((page_id, size_id))


def make_style(**overrides) -> dict:
    style = {
        "fill": None,
        "stroke": {"color": None, "width": 0.0, "style": "solid"},
        "radius": 0.0,
        "opacity": 1.0,
        "shadow": {"x": 0.0, "y": 0.0, "blur": 0.0, "spread": 0.0, "color": None},
        "textStyle": {
            "fontFamily": "sans-serif",
            "size": 16.0,
            "weight": 400,
            "italic": False,
            "lineHeight": 1.4,
            "letterSpacing": 0.0,
            "align": "left",
            "color": "#111111",
        },
    }
    style.update(overrides)
    return style


def assert_rgb_close(actual: tuple[int, int, int], expected: tuple[int, int, int], tol: int = 10, label: str = ""):
    diffs = [abs(a - e) for a, e in zip(actual, expected)]
    assert all(d <= tol for d in diffs), f"{label}: expected RGB{expected} +/-{tol}, got RGB{actual}"


def suite_1_fills_and_patterns(backend: BackendRpc, cef: CefWorker, view: dict, workdir: Path):
    card_id = str(uuid.uuid4())
    html = f'<main><div data-d="{card_id}" class="dots"></div></main>'
    css = (
        ':root { --tile: 20px; }\n'
        '.dots { position:absolute; left:0; top:0; width:200px; height:160px; '
        'background-color: #eeffaa; '
        'background-image: radial-gradient(circle, #11aa00 4px, transparent 4px); '
        'background-size: var(--tile) var(--tile); background-position: 0 0; }'
    )
    view, pid, sid = create_doc_boundary(backend, view, "DES340 Oracle", 400, 240, html, css)
    for fill_val in ["linear-gradient(180deg, #000000, #ffffff)", "#ffaaff"]:
        view = edit_project(
            backend,
            view,
            {
                "type": "update_elements",
                "page_id": pid,
                "patches": [
                    {
                        "id": card_id,
                        "size_id": sid,
                        "style": make_style(fill=fill_val),
                    }
                ],
            },
        )
    code = get_size_code(view, pid, sid)
    cef.load_page(
        {"/__editor_canvas__": ("s1.html", "text/html; charset=utf-8", wrap_doc_html(code["html"], code["css"], "s1"))},
        tag="s1",
    )
    cef.flush_paint()
    dot_rgb = cef.pixel_rgb(10, 10)
    base_rgb = cef.pixel_rgb(2, 2)
    assert_rgb_close(dot_rgb, (17, 170, 0), tol=12, label="DES-340/341 dot preserved after gradient->solid")
    assert_rgb_close(base_rgb, (255, 170, 255), tol=8, label="DES-340/341 solid base #ffaaff")

    sh_a, sh_b = str(uuid.uuid4()), str(uuid.uuid4())
    sh_html = f'<main><div data-d="{sh_a}" class="card"></div><div data-d="{sh_b}" class="card" style="left:200px"></div></main>'
    sh_css = (
        ':root { --bg: radial-gradient(circle, #11aa00 4px, transparent 4px) 0 0 / 20px 20px repeat #eeffaa; }\n'
        '.card { position:absolute; top:0; left:0; width:160px; height:120px; background: var(--bg); }\n'
    )
    view, sh_pid, sh_sid = create_doc_boundary(backend, view, "DES340 Shorthand", 400, 240, sh_html, sh_css)
    sh_page = next(p for p in view["project"]["pages"] if p["id"] == sh_pid)
    sh_size = next(s for s in sh_page["sizes"] if s["id"] == sh_sid)
    def _find_el(elems, eid):
        for el in elems:
            if el["id"] == eid:
                return el
            got = _find_el(el.get("children") or [], eid)
            if got is not None:
                return got
        return None
    sh_el = _find_el(sh_size.get("elements") or [], sh_a)
    if sh_el is not None:
        assert sh_el["style"].get("fill") == "#eeffaa", f"DES-340 shorthand fill must project #eeffaa, got {sh_el['style'].get('fill')}"
    rev_before_refusal = view["project"]["revision"]
    refused = backend.call_raw(
        "edit_project",
        revision=rev_before_refusal,
        command={
            "type": "update_elements",
            "page_id": sh_pid,
            "patches": [{"id": sh_a, "size_id": sh_sid, "style": make_style(fill="linear-gradient(180deg, #000000, #ffffff)")}],
        },
    )
    assert refused.get("error"), f"Whole-shorthand background:var(--bg) base-gradient must refuse atomically, got {refused}"
    assert backend.call("get_workspace")["project"]["revision"] == rev_before_refusal

    sh_cur = get_size_code(view, sh_pid, sh_sid)
    ov1, ov2 = str(uuid.uuid4()), str(uuid.uuid4())
    png_uri = make_solid_png_data_uri(20, 120, 240, 255, 16, 16)
    ov_req = workdir / "des341-overlay-req.json"
    ov_out = workdir / "des341-overlay-out.json"
    ov_req.write_text(
        json.dumps(
            {
                "html": sh_cur["html"],
                "css": sh_cur["css"],
                "element_id": sh_a,
                "width": 400.0,
                "ov1": ov1,
                "ov2": ov2,
                "png_uri": png_uri,
            }
        ),
        encoding="utf-8",
    )
    env = os.environ.copy()
    env["DESEGNOS_ORACLE_OVERLAY_REQ"] = str(ov_req)
    env["DESEGNOS_ORACLE_OVERLAY_OUT"] = str(ov_out)
    proc = subprocess.run(
        [
            "cargo",
            "test",
            "--locked",
            "-p",
            "desegnos-core",
            "--test",
            "authored_css_properties_matrix",
            "des350_v7_repros_shorthand_tokens_pseudo_uri_priority_wrap_ungroup_data_uri_disjoint_ai_and_html_locks",
            "--",
            "--exact",
        ],
        cwd=str(ROOT),
        env=env,
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert proc.returncode == 0, f"Real overlay writer/reader failed:\n{proc.stdout}\n{proc.stderr}"
    ov_res = json.loads(ov_out.read_text(encoding="utf-8"))
    assert ov_res["read_before_count"] == 2, f"Expected 2 pseudo overlays read back with PNG URI, got {ov_res}"
    assert ov_res["read_after_count"] == 1, f"Expected 1 pseudo overlay after removing #2, got {ov_res}"

    view = edit_project(
        backend,
        view,
        {
            "type": "set_layout_code",
            "page_id": sh_pid,
            "size_id": sh_sid,
            "code": {"html": sh_cur["html"], "css": ov_res["css_with_png"], "js": ""},
        },
    )
    code_png = get_size_code(view, sh_pid, sh_sid)
    cef.load_page(
        {"/__editor_canvas__": ("s1_png.html", "text/html; charset=utf-8", wrap_doc_html(code_png["html"], code_png["css"], "s1_png"))},
        tag="s1_png",
    )
    cef.flush_paint()
    assert_rgb_close(cef.pixel_rgb(40, 40), (20, 120, 240), tol=12, label="DES-341 PNG pseudo overlay #2 painted blue")

    view = edit_project(
        backend,
        view,
        {
            "type": "set_layout_code",
            "page_id": sh_pid,
            "size_id": sh_sid,
            "code": {"html": sh_cur["html"], "css": ov_res["css_after_remove"], "js": ""},
        },
    )
    sh_code = get_size_code(view, sh_pid, sh_sid)
    assert ov1 in sh_code["css"] and ov2 not in sh_code["css"], f"Removing PNG pseudo overlay #2 must keep #1 and drop #2:\n{sh_code['css']}"
    cef.load_page(
        {"/__editor_canvas__": ("s1_rm.html", "text/html; charset=utf-8", wrap_doc_html(sh_code["html"], sh_code["css"], "s1_rm"))},
        tag="s1_rm",
    )
    cef.flush_paint()
    removed_rgb = cef.pixel_rgb(40, 40)
    assert removed_rgb[0] > 180 and removed_rgb[2] < 160, f"DES-341 blue PNG overlay must be gone after removal, got {removed_rgb}"
    print("  [PASS] Suite 1: DES-340/341 real-backend gradient->solid + shorthand refusal + PNG pseudo overlay", dot_rgb, base_rgb, removed_rgb)
    return view


def suite_2_backdrop_filter_tokens(backend: BackendRpc, cef: CefWorker, view: dict):
    glass_id = str(uuid.uuid4())
    html = f'<main><div class="bg"></div><div data-d="{glass_id}" class="glass"></div></main>'
    css = (
        ':root { --lum: 1.5; --sat: 1.8; }\n'
        '.bg { position:absolute; inset:0; background: linear-gradient(90deg, #ff2200 50%, #0044ff 50%); }\n'
        '.glass { position:absolute; left:40px; top:40px; width:160px; height:100px; '
        'background: rgba(255,255,255,0.2); '
        'backdrop-filter: brightness(var(--lum)) blur(10px) saturate(var(--sat)); '
        '-webkit-backdrop-filter: brightness(var(--lum)) blur(10px) saturate(var(--sat)); }'
    )
    view, pid, sid = create_doc_boundary(backend, view, "DES342 Oracle", 400, 240, html, css)
    view = edit_project(
        backend,
        view,
        {
            "type": "update_elements",
            "page_id": pid,
            "patches": [{"id": glass_id, "size_id": sid, "style": make_style(backdropBlur=24.0)}],
        },
    )
    code = get_size_code(view, pid, sid)
    cef.load_page(
        {"/__editor_canvas__": ("s2.html", "text/html; charset=utf-8", wrap_doc_html(code["html"], code["css"], "s2"))},
        tag="s2",
    )
    bf1 = cef.eval_json(f'getComputedStyle(document.querySelector(\'[data-d="{glass_id}"]\')).backdropFilter', "bf1")
    assert bf1 == "brightness(1.5) blur(24px) saturate(1.8)", (bf1, code["css"])
    bf2 = cef.eval_json(
        f"(() => {{ document.documentElement.style.setProperty('--lum', '0.5'); "
        f"return getComputedStyle(document.querySelector('[data-d=\"{glass_id}\"]')).backdropFilter; }})()",
        "bf2",
    )
    assert bf2 == "brightness(0.5) blur(24px) saturate(1.8)", bf2
    print("  [PASS] Suite 2: DES-342 real-backend backdrop_blur 10->24 preserves live var(--lum) & order", bf1, "->", bf2)
    return view


def suite_3_svg_and_picture_mask(backend: BackendRpc, cef: CefWorker, view: dict):
    svg1 = str(uuid.uuid4())
    svg2 = str(uuid.uuid4())
    pic_id = str(uuid.uuid4())
    blue_png = make_solid_png_data_uri(30, 120, 240)
    html = (
        f'<main style="position:relative;width:400px;height:240px;background:#ffffff">'
        f'<svg data-d="{svg1}" class="cssSolid" style="position:absolute;left:10px;top:10px;width:100px;height:100px" viewBox="0 0 100 100">'
        f'<circle cx="30" cy="50" r="24"></circle><rect x="60" y="25" width="35" height="50"></rect></svg>'
        f'<svg data-d="{svg2}" class="cssSolid" style="position:absolute;left:120px;top:10px;width:100px;height:100px" viewBox="0 0 100 100">'
        f'<circle cx="30" cy="50" r="24"></circle><rect x="60" y="25" width="35" height="50"></rect></svg>'
        f'<picture data-d="{pic_id}" style="position:absolute;left:240px;top:10px;width:120px;height:120px;display:block">'
        f'<img src="{blue_png}" style="width:120px;height:120px;display:block"></picture>'
        f'</main>'
    )
    css = (
        '.cssSolid circle, .cssSolid rect { fill: #e03030; }\n'
        f'[data-d="{pic_id}"] > img {{ clip-path: circle(50%); }}'
    )
    view, page_id, size_id = create_doc_boundary(backend, view, "DES343 Oracle", 400, 240, html, css)
    for sel, decls in [
        (f"{svg1} circle", {"fill": "#10b981"}),
        (f"{svg1} rect", {"fill": "#10b981"}),
        (f"{pic_id} > img", {"clip-path": "inset(0 round 16px)"}),
    ]:
        view = edit_project(
            backend,
            view,
            {
                "type": "patch_layout_css",
                "page_id": page_id,
                "size_id": size_id,
                "selector_id": sel,
                "declarations": decls,
            },
        )
    code = get_size_code(view, page_id, size_id)
    cef.load_page(
        {"/__editor_canvas__": ("s3.html", "text/html; charset=utf-8", wrap_doc_html(code["html"], code["css"], "s3"))},
        tag="s3",
    )
    cef.flush_paint()
    assert_rgb_close(cef.pixel_rgb(40, 60), (16, 185, 129), tol=10, label="DES-343 SVG1 circle green")
    assert_rgb_close(cef.pixel_rgb(87, 60), (16, 185, 129), tol=10, label="DES-343 SVG1 rect green")
    assert_rgb_close(cef.pixel_rgb(150, 60), (224, 48, 48), tol=10, label="DES-343 SVG2 sibling still red")
    assert_rgb_close(cef.pixel_rgb(252, 22), (30, 120, 240), tol=10, label="DES-343 picture rounded corner painted")
    assert_rgb_close(cef.pixel_rgb(241, 11), (255, 255, 255), tol=10, label="DES-343 picture outer corner clipped")
    print("  [PASS] Suite 3: DES-343 real-backend SVG recolour + <picture> > img mask swap Chromium pixels")
    return view


def suite_4_dynamic_states_and_hover(backend: BackendRpc, cef: CefWorker, view: dict):
    acc_id, disc_id, email_id, ph_id, chk_id, anc_id = [str(uuid.uuid4()) for _ in range(6)]
    html = (
        '<main style="padding:16px;display:flex;flex-direction:column;gap:8px">'
        f'<button data-d="{acc_id}" id="acc" class="acc" aria-expanded="false" style="width:120px;height:32px">Accordion</button>'
        f'<div data-d="{disc_id}" id="disc" class="disc" data-state="closed" style="width:120px;height:32px">Disclosure</div>'
        f'<input data-d="{email_id}" id="email" class="email" type="email" value="ok@example.com" style="width:120px;height:32px">'
        f'<input data-d="{ph_id}" id="ph" class="ph" type="text" placeholder="Hint" value="filled" style="width:120px;height:32px">'
        f'<input data-d="{chk_id}" id="chk" class="chk" type="checkbox" checked style="width:24px;height:24px;appearance:none">'
        '<div class="importantParent" style="position:fixed;left:260px;top:40px;width:160px;height:80px">'
        f'<div data-d="{anc_id}" id="child" class="ancestorImportant" style="width:120px;height:48px">Hover child</div>'
        '</div></main>'
    )
    css = """
    .acc { background-color: #1a2b3c; }
    .acc[aria-expanded="true"] { background-color: #ff00aa; }
    .disc { background-color: #1a2b3c; }
    .disc[data-state="open"] { background-color: #ff00aa; }
    .email { background-color: #1a2b3c; }
    .email:invalid { background-color: #ff00aa; }
    .ph { background-color: #1a2b3c; }
    .ph:placeholder-shown { background-color: #ff00aa; }
    .chk { background-color: #1a2b3c; }
    .chk:not(:checked) { background-color: #ff00aa; }
    .importantParent { --bg: #1a2b3c; }
    .importantParent:hover { --bg: #ff00aa !important; }
    .ancestorImportant { background: var(--bg); --bg: inherit; }
    """
    view, pid, sid = create_doc_boundary(backend, view, "DES344 Oracle", 600, 400, html, css)
    for target in [acc_id, disc_id, email_id, ph_id, chk_id, anc_id]:
        view = edit_project(
            backend,
            view,
            {
                "type": "update_elements",
                "page_id": pid,
                "patches": [{"id": target, "size_id": sid, "style": make_style(fill="#008877")}],
            },
        )
    code = get_size_code(view, pid, sid)
    cef.load_page(
        {"/__editor_canvas__": ("s4.html", "text/html; charset=utf-8", wrap_doc_html(code["html"], code["css"], "s4"))},
        tag="s4",
    )
    green = "rgb(0, 136, 119)"
    magenta = "rgb(255, 0, 170)"

    resting = cef.eval_json(
        "['acc','disc','email','ph','chk','child'].map(id => [id, getComputedStyle(document.getElementById(id)).backgroundColor])",
        "s4_rest",
    )
    assert all(c == green for _, c in resting), f"Expected all resting green from real backend CSS, got {resting}\n{code['css']}"

    activated = cef.eval_json(
        """(() => {
          document.getElementById('acc').setAttribute('aria-expanded', 'true');
          document.getElementById('disc').setAttribute('data-state', 'open');
          document.getElementById('email').value = 'not-an-email';
          document.getElementById('ph').value = '';
          document.getElementById('chk').checked = false;
          return ['acc','disc','email','ph','chk'].map(id => [id, getComputedStyle(document.getElementById(id)).backgroundColor]);
        })()""",
        "s4_active",
    )
    assert all(c == magenta for _, c in activated), f"Expected all activated magenta, got {activated}\n{code['css']}"

    cef.flush_paint()
    cef.send("focus", focused=True)
    cef.send("move", x=10, y=10)
    cef.send("move", x=300, y=65)
    deadline = time.monotonic() + 4.0
    child_hover = None
    step = 0
    while time.monotonic() < deadline:
        step += 1
        cef.send("move", x=300 + (step % 5), y=65)
        child_hover = cef.eval_json("getComputedStyle(document.getElementById('child')).backgroundColor", "s4_hover")
        if child_hover == magenta:
            break
        time.sleep(0.05)
    assert child_hover == magenta, f"Expected real CEF pointer :hover magenta on shorthand background:var(--bg)+inherit, got {child_hover}\n{code['css']}"

    p1, p2, p3, p4, p5, p6, p7 = [str(uuid.uuid4()) for _ in range(7)]
    v7_html = (
        '<main style="position:relative;width:800px;height:360px">'
        f'<div class="p1" style="position:absolute;left:20px;top:20px;width:120px;height:60px"><div id="c1" data-d="{p1}" class="c1" style="--bg:#ffffff;width:100%;height:100%">1</div></div>'
        f'<div class="p2" style="position:absolute;left:160px;top:20px;width:120px;height:60px"><div id="c2" data-d="{p2}" class="c2" style="width:100%;height:100%">2</div></div>'
        f'<div class="p3" style="position:absolute;left:300px;top:20px;width:120px;height:60px"><div id="c3" data-d="{p3}" class="c3" style="width:100%;height:100%">3</div></div>'
        f'<div id="c4" data-d="{p4}" class="c4" style="--bg:#1a2b3c;position:absolute;left:440px;top:20px;width:120px;height:60px">4</div>'
        f'<div id="c5" data-d="{p5}" class="c5" style="position:absolute;left:580px;top:20px;width:120px;height:60px">5</div>'
        f'<div class="p6" style="position:absolute;left:20px;top:110px;width:120px;height:60px"><div id="c6" data-d="{p6}" class="c6" style="width:100%;height:100%">6</div></div>'
        f'<div class="p7" style="position:absolute;left:160px;top:110px;width:120px;height:60px"><button id="c7" data-d="{p7}" class="c7" style="width:100%;height:100%;border:0">7</button></div>'
        '</main>'
    )
    v7_css = """
    @layer a { .c2 { --bg: inherit !important; } }
    .p1, .p2, .p3 { --bg: #112233; }
    .p1:hover, .p2:hover, .p3:hover { --bg: #ff00aa; }
    .c1 { --bg: inherit !important; background-color: var(--bg); }
    .c2 { --bg: #ffffff !important; background-color: var(--bg); }
    .c3 { background-color: var(--bg); }
    @media (min-width: 1200px) { .c3 { --bg: #ffffff; } }
    .c4 { background-color: var(--bg); }
    .c4:hover { --bg: #ff00aa !important; }
    .c5:not(:hover) { --bg: #112233; }
    .c5:hover { --bg: #ff00aa; }
    .c5 { background: var(--bg); }
    .p6:not(:hover) { --bg: #112233; }
    .p6:hover { --bg: #ff00aa; }
    .c6 { background: var(--bg); }
    .p7:not(:focus-within) { --bg: #112233; }
    .p7:focus-within { --bg: #ff00aa; }
    .c7 { background: var(--bg); }
    """
    view, pid2, sid2 = create_doc_boundary(backend, view, "DES344 V7 Priority", 800, 360, v7_html, v7_css)
    for target in [p1, p2, p3, p4, p5, p6, p7]:
        view = edit_project(
            backend,
            view,
            {
                "type": "update_elements",
                "page_id": pid2,
                "patches": [{"id": target, "size_id": sid2, "style": make_style(fill="#008877")}],
            },
        )
    code2 = get_size_code(view, pid2, sid2)
    cef.load_page(
        {"/__editor_canvas__": ("s4_v7.html", "text/html; charset=utf-8", wrap_doc_html(code2["html"], code2["css"], "s4_v7"))},
        tag="s4_v7",
    )
    rest2 = cef.eval_json(
        "['c1','c2','c3','c4','c5','c6','c7'].map(id => [id, getComputedStyle(document.getElementById(id)).backgroundColor])",
        "s4_v7_rest",
    )
    assert all(c == green for _, c in rest2), f"DES-344 V7/V8/V9/V10 resting must all be green, got {rest2}\n{code2['css']}"
    cef.flush_paint()
    cef.send("focus", focused=True)
    for cid, hx, hy in [("c1", 80, 50), ("c2", 220, 50), ("c3", 360, 50), ("c4", 500, 50), ("c5", 640, 50), ("c6", 80, 140)]:
        cef.send("move", x=5, y=5)
        cef.send("move", x=hx, y=hy)
        deadline = time.monotonic() + 3.0
        hov = None
        step = 0
        while time.monotonic() < deadline:
            step += 1
            cef.send("move", x=hx + (step % 4), y=hy)
            hov = cef.eval_json(f"getComputedStyle(document.getElementById({json.dumps(cid)})).backgroundColor", f"hov_{cid}")
            if hov == magenta:
                break
            time.sleep(0.05)
        assert hov == magenta, f"DES-344 {cid} hover expected magenta, got {hov}\n{code2['css']}"
    fw = cef.eval_json(
        "(() => { const b = document.getElementById('c7'); b.focus(); return getComputedStyle(b).backgroundColor; })()",
        "s4_fw",
    )
    assert fw == magenta, f"DES-344 c7 focus-within expected magenta, got {fw}\n{code2['css']}"

    rot_id = str(uuid.uuid4())
    rot_html = f'<main style="position:relative;width:400px;height:300px"><div id="rb" data-d="{rot_id}" class="rb">R</div></main>'
    rot_css = ':root{--angle:10deg}.rb{position:absolute;left:100px;top:100px;width:100px;height:50px;background:#008877;transform:rotate(var(--angle))}.rb:hover{transform:scale(1.1)}'
    view, rpid, rsid = create_doc_boundary(backend, view, "DES344 Rotate", 400, 300, rot_html, rot_css)
    view = edit_project(
        backend,
        view,
        {"type": "update_elements", "page_id": rpid, "patches": [{"id": rot_id, "size_id": rsid, "rotation": 45.0}]},
    )
    rcode = get_size_code(view, rpid, rsid)
    cef.load_page(
        {"/__editor_canvas__": ("s4_rot.html", "text/html; charset=utf-8", wrap_doc_html(rcode["html"], rcode["css"], "s4_rot"))},
        tag="s4_rot",
    )
    rb_rect = cef.eval_json("(() => { const r = document.getElementById('rb').getBoundingClientRect(); return [r.width, r.height]; })()", "s4_rot_rect")
    assert abs(rb_rect[0] - 106.066) < 0.5 and abs(rb_rect[1] - 106.066) < 0.5, f"DES-344 45deg AABB expected ~106.066x106.066, got {rb_rect}\n{rcode['css']}"
    view = edit_project(
        backend,
        view,
        {"type": "update_elements", "page_id": rpid, "patches": [{"id": rot_id, "size_id": rsid, "rotation": 0.0}]},
    )
    rcode0 = get_size_code(view, rpid, rsid)
    cef.load_page(
        {"/__editor_canvas__": ("s4_rot0.html", "text/html; charset=utf-8", wrap_doc_html(rcode0["html"], rcode0["css"], "s4_rot0"))},
        tag="s4_rot0",
    )
    rb_rect0 = cef.eval_json("(() => { const r = document.getElementById('rb').getBoundingClientRect(); return [r.width, r.height]; })()", "s4_rot0_rect")
    assert abs(rb_rect0[0] - 100.0) < 0.5 and abs(rb_rect0[1] - 50.0) < 0.5, f"DES-344 0deg AABB expected 100x50, got {rb_rect0}\n{rcode0['css']}"
    view = edit_project(
        backend,
        view,
        {"type": "update_elements", "page_id": rpid, "patches": [{"id": rot_id, "size_id": rsid, "rotation": -30.0}]},
    )
    rcode_neg = get_size_code(view, rpid, rsid)
    cef.load_page(
        {"/__editor_canvas__": ("s4_rotn.html", "text/html; charset=utf-8", wrap_doc_html(rcode_neg["html"], rcode_neg["css"], "s4_rotn"))},
        tag="s4_rotn",
    )
    rb_neg = cef.eval_json("(() => { const el = document.getElementById('rb'); const cs = getComputedStyle(el); const r = el.getBoundingClientRect(); return {w: r.width, h: r.height, rot: cs.rotate, tf: cs.transform}; })()", "s4_rotn_rect")
    assert rb_neg["rot"] in ("none", "0deg"), f"DES-344 -30deg after 0deg must not emit independent rotate: {rb_neg}\n{rcode_neg['css']}"
    assert abs(rb_neg["w"] - 111.6025) < 0.6 and abs(rb_neg["h"] - 93.3013) < 0.6, f"DES-344 -30deg AABB expected ~111.6x93.3, got {rb_neg}\n{rcode_neg['css']}"
    print("  [PASS] Suite 4: DES-344 real-backend Fill edits + focus-within + effective Rotate (45/0/-30deg AABB + hover transform ownership)")
    return view


def suite_5_wrap_in_stack(backend: BackendRpc, cef: CefWorker, view: dict):
    def measure_boxes(html: str, css: str, ids: list[str], tag: str) -> dict[str, dict]:
        cef.load_page({"/__editor_canvas__": (f"{tag}.html", "text/html; charset=utf-8", wrap_doc_html(html, css, tag))}, tag=tag)
        return cef.eval_json(
            f"""(() => {{
              const out = {{}};
              for (const id of {json.dumps(ids)}) {{
                const r = document.querySelector('[data-d="' + id + '"]').getBoundingClientRect();
                out[id] = {{ x: Math.round(r.x * 10) / 10, y: Math.round(r.y * 10) / 10, w: Math.round(r.width * 10) / 10, h: Math.round(r.height * 10) / 10 }};
              }}
              return out;
            }})()""",
            tag,
        )

    def run_wrap_case(name: str, html: str, css: str, target_id: str, check_ids: list[str], tag: str):
        nonlocal view
        before = measure_boxes(html, css, check_ids, f"{tag}_b")
        view, pid, sid = create_doc_boundary(backend, view, name, 700, 420, html, css)
        grp = str(uuid.uuid4())
        b = before[target_id]
        view = edit_project(
            backend,
            view,
            {
                "type": "structure_document_layers",
                "page_id": pid,
                "size_id": sid,
                "edit": {
                    "kind": "group",
                    "group_id": grp,
                    "stack": True,
                    "rects": {target_id: {"x": b["x"], "y": b["y"], "width": b["w"], "height": b["h"]}},
                },
            },
        )
        code = get_size_code(view, pid, sid)
        after = measure_boxes(code["html"], code["css"], check_ids, f"{tag}_a")
        assert before == after, f"{name} shifted!\nBEFORE={before}\nAFTER={after}\nHTML={code['html']}\nCSS={code['css']}"
        return after

    a1, b1 = str(uuid.uuid4()), str(uuid.uuid4())
    run_wrap_case(
        "DES346 Block",
        f'<main class="blk"><div data-d="{a1}" class="a">A</div><div data-d="{b1}" class="b">B</div></main>',
        '.blk{width:400px;padding:20px;box-sizing:border-box}.a{width:120px;height:60px;margin-bottom:20px}.b{width:120px;height:60px}',
        a1, [a1, b1], "s5a",
    )

    a2, b2 = str(uuid.uuid4()), str(uuid.uuid4())
    run_wrap_case(
        "DES346 Flex Order",
        f'<main class="flx"><div data-d="{a2}" class="fa">A</div><div data-d="{b2}" class="fb">B</div></main>',
        '.flx{display:flex;gap:20px;width:400px;padding:10px;box-sizing:border-box}.fa{order:2;width:120px;height:60px}.fb{order:1;width:120px;height:60px}',
        a2, [a2, b2], "s5b",
    )

    a3, b3 = str(uuid.uuid4()), str(uuid.uuid4())
    after_flex_grow = run_wrap_case(
        "DES346 Flex 1 1 auto",
        f'<main style="position:relative"><div class="fg" style="position:absolute;left:200px;top:100px"><div data-d="{a3}" class="fi">A</div><div data-d="{b3}" class="fi">B</div></div></main>',
        '.fg{display:flex;width:350px;gap:20px}.fi{flex:1 1 auto;height:40px}',
        a3, [a3, b3], "s5c",
    )
    assert abs(after_flex_grow[b3]["x"] - 385.0) <= 1.0 and abs(after_flex_grow[b3]["w"] - 165.0) <= 1.0, after_flex_grow

    a4, b4 = str(uuid.uuid4()), str(uuid.uuid4())
    after_ib = run_wrap_case(
        "DES346 Inline-Block",
        f'<main style="padding-left:200px"><div data-d="{a4}" class="ib">A</div><div data-d="{b4}" class="ib">B</div></main>',
        '.ib{display:inline-block;width:60px;height:40px}',
        a4, [a4, b4], "s5d",
    )
    assert after_ib[b4]["x"] == 260.0, after_ib

    a5 = str(uuid.uuid4())
    after_grid = run_wrap_case(
        "DES346 Grid",
        f'<main class="grd"><div data-d="{a5}" class="ga">Col3</div></main>',
        '.grd{display:grid;grid-template-columns:200px 200px 200px;width:600px}.ga{grid-column:3;height:80px}',
        a5, [a5], "s5e",
    )
    assert after_grid[a5]["x"] == 400.0, after_grid

    a6, b6 = str(uuid.uuid4()), str(uuid.uuid4())
    after_shrink = run_wrap_case(
        "DES346 Default Flex Shrink",
        f'<main class="fs"><div data-d="{a6}" class="fsi">A</div><div data-d="{b6}" class="fsi">B</div></main>',
        '.fs{display:flex;width:250px;gap:10px}.fsi{width:180px;height:40px}',
        a6, [a6, b6], "s5f",
    )
    assert abs(after_shrink[a6]["w"] - 120.0) <= 1.0 and abs(after_shrink[b6]["w"] - 120.0) <= 1.0, after_shrink

    a7, b7 = str(uuid.uuid4()), str(uuid.uuid4())
    after_gh = run_wrap_case(
        "DES346 Grow Fixed Height",
        f'<main class="gh"><div data-d="{a7}" class="gha">A</div><div data-d="{b7}" class="ghb">B</div></main>',
        '.gh{display:flex;width:260px;height:90px;gap:20px}.gha{flex:1 1 80px;height:40px}.ghb{flex:1 1 80px;height:40px}',
        a7, [a7, b7], "s5g",
    )
    assert abs(after_gh[a7]["h"] - 40.0) <= 1.0 and abs(after_gh[a7]["w"] - 120.0) <= 1.0, after_gh

    a8, b8 = str(uuid.uuid4()), str(uuid.uuid4())
    after_pct_blk = run_wrap_case(
        "DES346 Pct Block",
        f'<main class="pb"><div data-d="{a8}" class="pba">A</div><div data-d="{b8}" class="pbb">B</div></main>',
        '.pb{width:400px}.pba{width:60%;height:40px}.pbb{width:120px;height:40px}',
        a8, [a8, b8], "s5h",
    )
    assert abs(after_pct_blk[a8]["w"] - 240.0) <= 1.0, after_pct_blk

    a9, b9 = str(uuid.uuid4()), str(uuid.uuid4())
    after_pct_flx = run_wrap_case(
        "DES346 Pct Flex",
        f'<main class="pf"><div data-d="{a9}" class="pfa">A</div><div data-d="{b9}" class="pfb">B</div></main>',
        '.pf{display:flex;width:420px}.pfa{width:50%;height:40px}.pfb{width:100px;height:40px}',
        a9, [a9, b9], "s5i",
    )
    assert abs(after_pct_flx[a9]["w"] - 210.0) <= 1.0, after_pct_flx

    a10, b10 = str(uuid.uuid4()), str(uuid.uuid4())
    run_wrap_case(
        "DES346 Auto Margin",
        f'<main class="am"><div data-d="{a10}" class="ama">A</div><div data-d="{b10}" class="amb">B</div></main>',
        '.am{display:flex;width:360px;height:90px}.ama{width:80px;height:40px;margin:0 0 0 auto}.amb{width:80px;height:40px}',
        a10, [a10, b10], "s5j",
    )

    a11, b11 = str(uuid.uuid4()), str(uuid.uuid4())
    run_wrap_case(
        "DES346 2-Line Inline-Block",
        f'<main style="padding:20px;font:16px/20px sans-serif"><div data-d="{a11}" class="ib2">Line1<br>Line2</div><div data-d="{b11}" class="ib2">B</div></main>',
        '.ib2{display:inline-block;width:90px}',
        a11, [a11, b11], "s5k",
    )

    au, bu = str(uuid.uuid4()), str(uuid.uuid4())
    ug_html = f'<main class="ug"><div data-d="{au}" class="uga">A</div><div data-d="{bu}" class="ugb">B</div></main>'
    ug_css = '.ug{display:flex;width:320px;gap:15px;padding:15px;box-sizing:border-box}.uga{width:100px;height:40px}.ugb{width:100px;height:40px}'
    ug_before = measure_boxes(ug_html, ug_css, [au, bu], "s5u_b")
    view, ug_pid, ug_sid = create_doc_boundary(backend, view, "DES346 Ungroup", 400, 200, ug_html, ug_css)
    ug_grp = str(uuid.uuid4())
    view = edit_project(
        backend,
        view,
        {
            "type": "structure_document_layers",
            "page_id": ug_pid,
            "size_id": ug_sid,
            "edit": {
                "kind": "group",
                "group_id": ug_grp,
                "stack": True,
                "rects": {au: {"x": ug_before[au]["x"], "y": ug_before[au]["y"], "width": ug_before[au]["w"], "height": ug_before[au]["h"]}},
            },
        },
    )
    view = edit_project(
        backend,
        view,
        {
            "type": "structure_document_layers",
            "page_id": ug_pid,
            "size_id": ug_sid,
            "edit": {
                "kind": "ungroup",
                "group_id": ug_grp,
                "rects": {au: {"x": ug_before[au]["x"], "y": ug_before[au]["y"], "width": ug_before[au]["w"], "height": ug_before[au]["h"]}},
            },
        },
    )
    ug_code = get_size_code(view, ug_pid, ug_sid)
    ug_after = measure_boxes(ug_code["html"], ug_code["css"], [au, bu], "s5u_a")
    assert ug_before == ug_after, f"DES-346 Ungroup shifted/overlapped!\nBEFORE={ug_before}\nAFTER={ug_after}\nCSS={ug_code['css']}"

    r1, r2 = str(uuid.uuid4()), str(uuid.uuid4())
    run_wrap_case(
        "DES346 Logical Relative Inset",
        f'<main style="padding:20px"><div data-d="{r1}" class="li">A</div><div data-d="{r2}" class="lb">B</div></main>',
        '.li{position:relative;inset-inline-start:14px;inset-block-start:7px;width:130px;height:65px}.lb{width:130px;height:40px}',
        r1, [r1, r2], "s5_linset",
    )

    lv1, lv2 = str(uuid.uuid4()), str(uuid.uuid4())
    after_lv = run_wrap_case(
        "DES346 Local Width Var",
        f'<main style="width:400px"><div data-d="{lv1}" class="lv">A</div><div data-d="{lv2}" class="lv2">B</div></main>',
        '.lv{--local-width:120px;width:var(--local-width);height:40px}.lv2{width:100px;height:40px}',
        lv1, [lv1, lv2], "s5_lvar",
    )
    assert abs(after_lv[lv1]["w"] - 120.0) <= 1.0, after_lv

    fi1, fi2 = str(uuid.uuid4()), str(uuid.uuid4())
    run_wrap_case(
        "DES346 Important Author Width Shrink",
        f'<main class="fim"><div data-d="{fi1}" class="fii hi">A</div><div data-d="{fi2}" class="fii">B</div></main>',
        '.fim{display:flex;width:250px;gap:10px}.fii.hi{width:150px!important;height:40px}.fii{width:150px;height:40px}',
        fi1, [fi1, fi2], "s5_fimp",
    )

    ibh1, ibh2 = str(uuid.uuid4()), str(uuid.uuid4())
    after_ibh = run_wrap_case(
        "DES346 Inline-Block 40px Border-None + 2-Line Overflow",
        f'<main style="font:16px/21px sans-serif"><div data-d="{ibh1}" class="ibh">L1<br>L2</div><div data-d="{ibh2}" class="ibh">B</div></main>',
        '.ibh{display:inline-block;width:60px;height:40px;border-width:1px}',
        ibh1, [ibh1, ibh2], "s5_ibh",
    )
    assert abs(after_ibh[ibh1]["h"] - 40.0) <= 0.5, after_ibh

    mb1, mb2, mb3 = str(uuid.uuid4()), str(uuid.uuid4()), str(uuid.uuid4())
    mb_html = f'<main style="padding:20px"><div data-d="{mb1}" class="mb">1</div><div data-d="{mb2}" class="mb">2</div><div data-d="{mb3}" class="mb">3</div></main>'
    mb_css = '.mb{width:120px;height:50px}'
    mb_before = measure_boxes(mb_html, mb_css, [mb1, mb2, mb3], "s5_mb_b")
    view, mb_pid, mb_sid = create_doc_boundary(backend, view, "DES346 Multi Block", 400, 300, mb_html, mb_css)
    mb_grp = str(uuid.uuid4())
    view = edit_project(
        backend,
        view,
        {
            "type": "structure_document_layers",
            "page_id": mb_pid,
            "size_id": mb_sid,
            "edit": {
                "kind": "group",
                "group_id": mb_grp,
                "stack": True,
                "rects": {
                    mb1: {"x": mb_before[mb1]["x"], "y": mb_before[mb1]["y"], "width": mb_before[mb1]["w"], "height": mb_before[mb1]["h"]},
                    mb2: {"x": mb_before[mb2]["x"], "y": mb_before[mb2]["y"], "width": mb_before[mb2]["w"], "height": mb_before[mb2]["h"]},
                },
            },
        },
    )
    mb_code = get_size_code(view, mb_pid, mb_sid)
    mb_after = measure_boxes(mb_code["html"], mb_code["css"], [mb1, mb2, mb3], "s5_mb_a")
    assert mb_before == mb_after, f"DES-346 Multi-block wrap shifted 3rd sibling!\nBEFORE={mb_before}\nAFTER={mb_after}\nCSS={mb_code['css']}"

    sp1, sp2 = str(uuid.uuid4()), str(uuid.uuid4())
    after_sp = run_wrap_case(
        "DES346 Specificity Token Width",
        f'<main style="width:400px"><div data-d="{sp1}" class="a special">A</div><div data-d="{sp2}" class="b">B</div></main>',
        '.a.special{--w:123px}.a{--w:276px;width:var(--w);height:50px}.b{width:100px;height:40px}',
        sp1, [sp1, sp2], "s5_spvar",
    )
    assert abs(after_sp[sp1]["w"] - 123.0) <= 0.5, after_sp

    hv1, hv2 = str(uuid.uuid4()), str(uuid.uuid4())
    after_hv = run_wrap_case(
        "DES346 Hover Token Rest Width",
        f'<main style="width:400px"><div data-d="{hv1}" class="ah">A</div><div data-d="{hv2}" class="bh">B</div></main>',
        '.ah{--actual:127px;width:var(--actual);height:50px}.ah:hover{--actual:170px}.bh{width:100px;height:40px}',
        hv1, [hv1, hv2], "s5_hvvar",
    )
    assert abs(after_hv[hv1]["w"] - 127.0) <= 0.5, after_hv

    fr1, fr2, fr3 = str(uuid.uuid4()), str(uuid.uuid4()), str(uuid.uuid4())
    fr_html = f'<main class="frow" style="padding:20px"><div data-d="{fr1}" class="fi">1</div><div data-d="{fr2}" class="fi">2</div><div data-d="{fr3}" class="fi">3</div></main>'
    fr_css = '.frow{display:flex;flex-direction:row;gap:20px}.fi{width:80px;height:40px}'
    fr_before = measure_boxes(fr_html, fr_css, [fr1, fr2, fr3], "s5_fr_b")
    view, fr_pid, fr_sid = create_doc_boundary(backend, view, "DES346 Flex Row Multi", 400, 200, fr_html, fr_css)
    fr_rev0 = view["project"]["revision"]
    bad_noncontig = backend.call_raw(
        "edit_project",
        revision=fr_rev0,
        command={
            "type": "structure_document_layers",
            "page_id": fr_pid,
            "size_id": fr_sid,
            "edit": {
                "kind": "group",
                "group_id": str(uuid.uuid4()),
                "stack": True,
                "rects": {
                    fr1: {"x": fr_before[fr1]["x"], "y": fr_before[fr1]["y"], "width": fr_before[fr1]["w"], "height": fr_before[fr1]["h"]},
                    fr3: {"x": fr_before[fr3]["x"], "y": fr_before[fr3]["y"], "width": fr_before[fr3]["w"], "height": fr_before[fr3]["h"]},
                },
            },
        },
    )
    assert bad_noncontig.get("error"), f"Non-contiguous flex wrap must refuse: {bad_noncontig}"
    view = edit_project(
        backend,
        view,
        {
            "type": "structure_document_layers",
            "page_id": fr_pid,
            "size_id": fr_sid,
            "edit": {
                "kind": "group",
                "group_id": str(uuid.uuid4()),
                "stack": True,
                "rects": {
                    fr1: {"x": fr_before[fr1]["x"], "y": fr_before[fr1]["y"], "width": fr_before[fr1]["w"], "height": fr_before[fr1]["h"]},
                    fr2: {"x": fr_before[fr2]["x"], "y": fr_before[fr2]["y"], "width": fr_before[fr2]["w"], "height": fr_before[fr2]["h"]},
                },
            },
        },
    )
    fr_code = get_size_code(view, fr_pid, fr_sid)
    fr_after = measure_boxes(fr_code["html"], fr_code["css"], [fr1, fr2, fr3], "s5_fr_a")
    assert fr_before == fr_after, f"DES-346 Contiguous flex row wrap shifted sibling!\nBEFORE={fr_before}\nAFTER={fr_after}\nCSS={fr_code['css']}"

    as1, as2, as3 = str(uuid.uuid4()), str(uuid.uuid4()), str(uuid.uuid4())
    as_html = f'<main class="fas"><div data-d="{as1}" class="as1">1</div><div data-d="{as2}" class="as2">2</div><div data-d="{as3}" class="as3">3</div></main>'
    as_css = '.fas{display:flex;height:150px;gap:10px;align-items:center}.as1{width:60px;height:40px;align-self:flex-start}.as2{width:60px;height:40px;align-self:flex-end}.as3{width:60px;height:40px}'
    as_before = measure_boxes(as_html, as_css, [as1, as2, as3], "s5_as_b")
    view, as_pid, as_sid = create_doc_boundary(backend, view, "DES346 AlignSelf", 400, 200, as_html, as_css)
    view = edit_project(
        backend,
        view,
        {
            "type": "structure_document_layers",
            "page_id": as_pid,
            "size_id": as_sid,
            "edit": {
                "kind": "group",
                "group_id": str(uuid.uuid4()),
                "stack": True,
                "rects": {
                    as1: {"x": as_before[as1]["x"], "y": as_before[as1]["y"], "width": as_before[as1]["w"], "height": as_before[as1]["h"]},
                    as2: {"x": as_before[as2]["x"], "y": as_before[as2]["y"], "width": as_before[as2]["w"], "height": as_before[as2]["h"]},
                },
            },
        },
    )
    as_code = get_size_code(view, as_pid, as_sid)
    as_after = measure_boxes(as_code["html"], as_code["css"], [as1, as2, as3], "s5_as_a")
    assert as_before == as_after, f"DES-346 align-self multi-wrap drifted!\nBEFORE={as_before}\nAFTER={as_after}\nCSS={as_code['css']}"

    tdst, tmv = str(uuid.uuid4()), str(uuid.uuid4())
    tr_html = f'<main style="position:relative;width:600px;height:400px"><div data-d="{tdst}" class="tdst"></div><div data-d="{tmv}" class="tmv">M</div></main>'
    tr_css = '.tdst{position:absolute;left:250px;top:100px;width:200px;height:200px;border:6px solid #000;padding:15px}.tmv{position:absolute;left:286px;top:151px;width:60px;height:40px;transform:translate(20px,18px)}'
    tr_before = measure_boxes(tr_html, tr_css, [tdst, tmv], "s5_tr_b")
    view, tr_pid, tr_sid = create_doc_boundary(backend, view, "DES346 Translate Reparent", 600, 400, tr_html, tr_css)
    local_x = tr_before[tmv]["x"] - (tr_before[tdst]["x"] + 6.0)
    local_y = tr_before[tmv]["y"] - (tr_before[tdst]["y"] + 6.0)
    view = edit_project(
        backend,
        view,
        {
            "type": "structure_document_layers",
            "page_id": tr_pid,
            "size_id": tr_sid,
            "edit": {
                "kind": "reparent",
                "parent": tdst,
                "before": [],
                "next": None,
                "rects": {tmv: {"x": local_x, "y": local_y, "width": tr_before[tmv]["w"], "height": tr_before[tmv]["h"]}},
            },
        },
    )
    tr_code = get_size_code(view, tr_pid, tr_sid)
    tr_after = measure_boxes(tr_code["html"], tr_code["css"], [tdst, tmv], "s5_tr_a")
    assert tr_before == tr_after, f"DES-346 own-translate reparent shifted!\nBEFORE={tr_before}\nAFTER={tr_after}\nCSS={tr_code['css']}"

    print("  [PASS] Suite 5: DES-346 18 Wrap-in-Stack + align-self + own-translate Reparent + Ungroup exact Chromium rects")
    return view


def suite_6_website_import_paint(cef: CefWorker, workdir: Path):
    green_png_upper = make_solid_png_data_uri(0, 200, 80, 255, 24, 24).replace(
        "data:image/png;base64,", "DATA:IMAGE/PNG;BASE64,", 1
    )
    teal_png_unpadded = make_solid_png_data_uri(24, 130, 175, 255, 16, 16).rstrip("=")
    magenta_avif = (
        "data:image/avif;base64,"
        "AAAAIGZ0eXBhdmlmAAAAAGF2aWZtaWYxbWlhZk1BMUIAAADrbWV0YQAAAAAAAAAhaGRscgAAAAAAAAAAcGljdAAAAAAAAAAAAAAAAAAAAAAOcGl0bQAAAAAAAQAAAB5pbG9jAAAAAEQAAAEAAQAAAAEAAAETAAAAIgAAAChpaW5mAAAAAAABAAAAGmluZmUCAAAAAAEAAGF2MDFDb2xvcgAAAABqaXBycAAAAEtpcGNvAAAAFGlzcGUAAAAAAAAAEAAAABAAAAAQcGl4aQAAAAADCAgIAAAADGF2MUOBAAwAAAAAE2NvbHJuY2x4AAEADQAGgAAAABdpcG1hAAAAAAAAAAEAAQQBAoMEAAAAKm1kYXQSAAoJGAz/2CAhoNCAMhMQAAAAFLm5TqlNETA+IIq/J+SA"
    )
    orange_svg_pct = (
        "data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22"
        "%20width%3D%2224%22%20height%3D%2224%22%3E"
        "%3Crect%20width%3D%2224%22%20height%3D%2224%22%20fill%3D%22%23ff6600%22%2F%3E%3C%2Fsvg%3E"
    )
    target_html = f"""<!doctype html>
    <html><head><meta charset="utf-8"><title>DES-347 Paint Cases</title>
    <style>
      html {{ background: transparent; }}
      body {{ margin: 0; padding: 0; min-height: 240px; background-color: rgb(0, 229, 255); }}
      #layered {{
        position: absolute; left: 20px; top: 20px; width: 120px; height: 80px;
        background-color: #ffffff;
        background-image: none, url({green_png_upper});
        background-position: 0 0, 100% 100%;
        background-repeat: no-repeat, no-repeat;
        background-size: auto, 40px 40px;
      }}
      #svgbg {{
        position: absolute; left: 160px; top: 20px; width: 80px; height: 80px;
        background-image: url("{orange_svg_pct}");
        background-size: 80px 80px;
        background-repeat: no-repeat;
      }}
      #blend {{
        position: absolute; left: 260px; top: 20px; width: 120px; height: 80px;
        background-color: #ff0000;
        background-image: linear-gradient(#00ff00, #00ff00);
        background-blend-mode: multiply;
      }}
      #unpad {{
        position: absolute; left: 20px; top: 120px; width: 80px; height: 60px;
        background-image: url("{teal_png_unpadded}");
        background-size: 80px 60px;
        background-repeat: no-repeat;
      }}
      #avifbg {{
        position: absolute; left: 120px; top: 120px; width: 80px; height: 60px;
        background-image: url("{magenta_avif}");
        background-size: 80px 60px;
        background-repeat: no-repeat;
      }}
    </style></head>
    <body>
      <div id="layered"></div>
      <div id="svgbg"></div>
      <div id="blend"></div>
      <div id="unpad"></div>
      <div id="avifbg"></div>
    </body></html>
    """
    extractor_src = EXTRACTOR_JS.read_text(encoding="utf-8")
    host_html = (
        "<!doctype html><html><head><meta charset='utf-8'></head><body>"
        "<script>"
        "addEventListener('message', e => {"
        "  if (e.data && (e.data.type === 'desegnos-extract' || e.data.type === 'desegnos-extract-error')) {"
        "    window.ipc.postMessage('extract:' + JSON.stringify(e.data));"
        "  }"
        "});"
        "addEventListener('load', () => window.ipc.postMessage('s6_host'), {once:true});"
        "</script>"
        '<iframe src="desegnos-canvas://editor/runner.html?id=des347&url=/target.html&width=640" '
        'style="width:640px;height:975px;border:0"></iframe>'
        "</body></html>"
    )
    runner_html = (
        "<!doctype html><html><head><meta charset='utf-8'></head>"
        "<body><div id='stage'></div><script src='/extractor.js'></script></body></html>"
    )
    cef.load_page(
        {
            "/__editor_canvas__": ("s6_host.html", "text/html; charset=utf-8", host_html),
            "/runner.html": ("s6_runner.html", "text/html; charset=utf-8", runner_html),
            "/extractor.js": ("extractor.js", "application/javascript; charset=utf-8", extractor_src),
            "/target.html": ("s6_target.html", "text/html; charset=utf-8", target_html),
        },
        tag="s6_host",
    )
    ev = cef.wait(lambda ev: ev.get("event") == "ipc" and ev.get("message", "").startswith("extract:"), timeout=20)
    payload = json.loads(ev["message"][len("extract:") :])
    assert payload["type"] == "desegnos-extract", payload
    capture = payload["capture"]
    capture["site"] = "des347-oracle"
    capture["route"] = "/"
    capture["url"] = "http://127.0.0.1:4321/index.html"

    cap_json = workdir / "des347-capture.json"
    out_dir = workdir / "des347-exported"
    cap_json.write_text(json.dumps(capture), encoding="utf-8")
    env = os.environ.copy()
    env["DESEGNOS_ORACLE_CAPTURE_JSON"] = str(cap_json)
    env["DESEGNOS_ORACLE_OUT_DIR"] = str(out_dir)
    proc = subprocess.run(
        [
            "cargo",
            "test",
            "--locked",
            "-p",
            "desegnos-desktop",
            "--lib",
            "website_import::tests::des347_import_website_pages_decodes_case_insensitive_png_and_percent_svg_and_warns_on_invalid",
            "--",
            "--exact",
        ],
        cwd=str(ROOT),
        env=env,
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert proc.returncode == 0, f"Real import_website_pages pipeline failed:\n{proc.stdout}\n{proc.stderr}"
    meta = json.loads((out_dir / "oracle-meta.json").read_text(encoding="utf-8"))
    assert meta["pictures"] == 4, f"Expected uppercase PNG, percent SVG, unpadded PNG, and AVIF imported, got {meta}"
    assert meta["warnings"] == [], f"Expected zero import warnings for valid data URIs, got {meta}"

    manifest = {}
    mime_map = {
        ".html": "text/html; charset=utf-8",
        ".css": "text/css; charset=utf-8",
        ".js": "application/javascript; charset=utf-8",
        ".png": "image/png",
        ".svg": "image/svg+xml",
        ".jpg": "image/jpeg",
        ".jpeg": "image/jpeg",
        ".webp": "image/webp",
        ".gif": "image/gif",
    }
    page_file = meta.get("page_file", "index.html").replace("\\", "/")
    for rel in meta["files"]:
        norm_rel = rel.replace("\\", "/")
        src_file = out_dir / rel
        ext = src_file.suffix.lower()
        mime = mime_map.get(ext, "application/octet-stream")
        safe_name = "s6_imp_" + norm_rel.replace("/", "_")
        dst_file = cef.root / safe_name
        dst_file.write_bytes(src_file.read_bytes())
        manifest["/" + norm_rel] = {"file": safe_name, "mime": mime}
        if norm_rel == page_file:
            manifest["/__editor_canvas__"] = {"file": safe_name, "mime": mime}
    cef.send("files", files=manifest)
    prev_serial = cef.paint_serial
    cef.send("load", url="desegnos-canvas://editor/__editor_canvas__")
    cef.wait(lambda ev: ev.get("event") == "paint" and ev.get("serial", 0) > prev_serial, timeout=15)
    deadline = time.monotonic() + 12.0
    rects = None
    while time.monotonic() < deadline:
        rects = cef.eval_json(
            """(() => {
              const frames = [...document.querySelectorAll('iframe.desegnos-layout')];
              const vis = frames.find(f => getComputedStyle(f).display !== 'none');
              const doc = vis ? vis.contentDocument : document;
              if (!doc || doc.readyState !== 'complete') return null;
              const page = doc.querySelector('.desegnos-page');
              if (!page) return null;
              const fr = vis ? vis.getBoundingClientRect() : { x: 0, y: 0 };
              const pr = page.getBoundingClientRect();
              if (pr.width < 10 || pr.height < 10) return null;
              const kids = [...doc.querySelectorAll('.desegnos-page [data-desegnos-id]')].map(el => {
                const r = el.getBoundingClientRect();
                const cs = doc.defaultView.getComputedStyle(el);
                return { x: fr.x + r.x, y: fr.y + r.y, w: r.width, h: r.height, bgImg: cs.backgroundImage, blend: cs.backgroundBlendMode };
              });
              return { page: { x: fr.x + pr.x, y: fr.y + pr.y, w: pr.width, h: pr.height }, kids };
            })()""",
            "s6_rects",
        )
        if rects is not None:
            break
        time.sleep(0.05)
    assert rects is not None, "Timed out waiting for exported layout iframe"
    cef.flush_paint()
    pr = rects["page"]
    assert_rgb_close(
        cef.pixel_rgb(int(pr["x"] + 5), int(pr["y"] + pr["h"] - 10)),
        (0, 229, 255),
        tol=6,
        label="DES-347 exported canvas cyan left",
    )
    assert_rgb_close(
        cef.pixel_rgb(int(pr["x"] + pr["w"] * 0.5), int(pr["y"] + pr["h"] - 10)),
        (0, 229, 255),
        tol=6,
        label="DES-347 exported canvas cyan center",
    )
    png_boxes = [k for k in rects["kids"] if ".png" in k["bgImg"]]
    layered_box = next(k for k in png_boxes if "none," in k["bgImg"])
    single_png_boxes = sorted([k for k in png_boxes if "none," not in k["bgImg"]], key=lambda k: k["x"])
    unpad_box, avif_box = single_png_boxes[0], single_png_boxes[1]
    svg_box = next(k for k in rects["kids"] if ".svg" in k["bgImg"])
    blend_box = next(k for k in rects["kids"] if k["blend"] == "multiply")
    assert_rgb_close(
        cef.pixel_rgb(int(layered_box["x"] + 8), int(layered_box["y"] + 8)),
        (255, 255, 255),
        tol=6,
        label="DES-347 exported none slot white",
    )
    assert_rgb_close(
        cef.pixel_rgb(int(layered_box["x"] + layered_box["w"] - 10), int(layered_box["y"] + layered_box["h"] - 10)),
        (0, 200, 80),
        tol=10,
        label="DES-347 exported uppercase PNG tile",
    )
    assert_rgb_close(
        cef.pixel_rgb(int(unpad_box["x"] + unpad_box["w"] * 0.5), int(unpad_box["y"] + unpad_box["h"] * 0.5)),
        (24, 130, 175),
        tol=10,
        label="DES-347 exported unpadded base64 PNG teal",
    )
    assert_rgb_close(
        cef.pixel_rgb(int(avif_box["x"] + avif_box["w"] * 0.5), int(avif_box["y"] + avif_box["h"] * 0.5)),
        (194, 23, 125),
        tol=14,
        label="DES-347 exported AVIF magenta",
    )
    assert_rgb_close(
        cef.pixel_rgb(int(svg_box["x"] + svg_box["w"] * 0.5), int(svg_box["y"] + svg_box["h"] * 0.5)),
        (255, 102, 0),
        tol=10,
        label="DES-347 exported percent-encoded SVG tile",
    )
    assert_rgb_close(
        cef.pixel_rgb(int(blend_box["x"] + blend_box["w"] * 0.5), int(blend_box["y"] + blend_box["h"] * 0.5)),
        (0, 0, 0),
        tol=6,
        label="DES-347 exported multiply blend black",
    )
    print("  [PASS] Suite 6: DES-347 real website-extractor -> import_website_pages (PNG/unpadded/SVG/AVIF) -> direct_export_bundle verified in Chromium pixels")


def suite_7_des351_locked_class_and_tokens(backend: BackendRpc, cef: CefWorker, view: dict):
    locked_id, free_id = str(uuid.uuid4()), str(uuid.uuid4())
    html = (
        '<style>.locked { outline: 0; }</style>'
        '<main style="position:relative">'
        f'<div class="parent theme default" style="--paint: #112233"><div data-d="{locked_id}" data-d-locked="true" class="locked" '
        'style="position:absolute;left:20px;top:20px;width:100px;height:100px">Locked</div></div>'
        f'<div data-d="{free_id}" class="free" '
        'style="position:absolute;left:160px;top:20px;width:100px;height:100px">Free</div>'
        '</main>'
    )
    css = (
        ':root { --bg: #112233; --free-bg: #445566; --anim: tint; }\n'
        '@keyframes tint { from, to { outline-color: #112233; } }\n'
        '@keyframes ancFade { from, to { opacity: 1; } }\n'
        '@keyframes freeAnim { from, to { outline-color: #445566; } }\n'
        '.parent { --pbg: #112233; --fade: 1; opacity: var(--fade); filter: brightness(1); padding: 0px; position: relative; left: 0px; animation: ancFade 1s -0.5s infinite paused; }\n'
        '.locked { background-color: var(--bg); border-color: var(--pbg); color: var(--paint); animation: var(--anim) 1s -0.5s infinite paused; }\n'
        '.theme.accent .locked { background-color: #ee3344 !important; }\n'
        '.free { background-color: var(--free-bg); animation: freeAnim 1s -0.5s infinite paused; }\n'
    )
    view, pid, sid = create_doc_boundary(backend, view, "DES351 Oracle", 400, 240, html, css)
    rev0 = view["project"]["revision"]
    orig_code = get_size_code(view, pid, sid)
    orig_css = orig_code["css"]
    orig_html = orig_code["html"]

    for bad_css in [
        orig_css.replace("background-color: var(--bg)", "background-color: #a21100"),
        orig_css.replace("--bg: #112233", "--bg: #a21100"),
        orig_css.replace("--pbg: #112233", "--pbg: #a21100"),
        orig_css.replace("outline-color: #112233", "background: #ee3344"),
        orig_css.replace("opacity: 1;", "opacity: 0.3;"),
        orig_css.replace("animation: ancFade", "animation: freeAnim"),
        orig_css.replace("padding: 0px;", "padding: 40px;"),
        orig_css.replace("left: 0px;", "left: 80px;"),
        orig_css.replace("--fade: 1", "--fade: 0.3"),
        orig_css.replace("brightness(1)", "brightness(0.5)"),
    ]:
        for cmd in [
            {
                "type": "apply_code_drafts",
                "layouts": [{"page_id": pid, "size_id": sid, "css": {"expected": orig_css, "text": bad_css}}],
            },
            {
                "type": "publish_code_drafts",
                "layouts": [{"page_id": pid, "size_id": sid, "css": {"expected": orig_css, "text": bad_css}}],
            },
            {
                "type": "set_layout_code",
                "page_id": pid,
                "size_id": sid,
                "code": {"html": orig_html, "css": bad_css, "js": ""},
            },
        ]:
            res = backend.call_raw("edit_project", revision=rev0, command=cmd)
            assert res.get("error"), f"DES-351 expected refusal for {cmd['type']}, got {res}"

    for bad_html in [
        orig_html.replace("outline: 0;", "background: #22aabb !important;"),
        orig_html.replace("--paint: #112233", "--paint: #ee3344"),
        orig_html.replace("theme default", "theme accent"),
    ]:
        res = backend.call_raw(
            "edit_project",
            revision=rev0,
            command={
                "type": "set_layout_code",
                "page_id": pid,
                "size_id": sid,
                "code": {"html": bad_html, "css": orig_css, "js": ""},
            },
        )
        assert res.get("error"), f"DES-351 V7 HTML-side edit must refuse, got {res}"

    good_css = (
        orig_css.replace("--free-bg: #445566", "--free-bg: #a21100")
        + '\n.free::before { content: ""; position: absolute; inset: 0; background: rgba(162, 17, 0, 0.5); }\n'
    )
    view = edit_project(
        backend,
        view,
        {
            "type": "apply_code_drafts",
            "layouts": [{"page_id": pid, "size_id": sid, "css": {"expected": orig_css, "text": good_css}}],
        },
    )
    code = get_size_code(view, pid, sid)
    cef.load_page(
        {"/__editor_canvas__": ("s7.html", "text/html; charset=utf-8", wrap_doc_html(code["html"], code["css"], "s7"))},
        tag="s7",
    )
    cef.flush_paint()
    assert_rgb_close(cef.pixel_rgb(60, 60), (17, 34, 51), tol=6, label="DES-351 locked pixel untouched")
    assert_rgb_close(cef.pixel_rgb(200, 60), (162, 17, 0), tol=6, label="DES-351 unlocked .free + ::before updated")

    fl_free, fl_lock = str(uuid.uuid4()), str(uuid.uuid4())
    fl_html = f'<main class="flrow"><div data-d="{fl_free}" class="flfree">Free</div><div data-d="{fl_lock}" data-d-locked="true" class="fllock">Lock</div></main>'
    fl_css = '.flrow{display:flex;gap:10px}.flfree{width:90px;height:60px;background:#cc2222}.fllock{width:100px;height:60px;background:#112233}'
    view, fl_pid, fl_sid = create_doc_boundary(backend, view, "DES351 Flow Sibling", 400, 200, fl_html, fl_css)
    fl_rev0 = view["project"]["revision"]
    fl_code0 = get_size_code(view, fl_pid, fl_sid)
    for bad_cmd in [
        {
            "type": "apply_code_drafts",
            "layouts": [{"page_id": fl_pid, "size_id": fl_sid, "css": {"expected": fl_code0["css"], "text": fl_code0["css"].replace("width:90px", "width:180px")}}],
        },
        {
            "type": "update_elements",
            "page_id": fl_pid,
            "patches": [{"id": fl_free, "size_id": fl_sid, "visible": False}],
        },
        {
            "type": "delete_elements",
            "page_id": fl_pid,
            "size_id": fl_sid,
            "ids": [fl_free],
        },
    ]:
        res = backend.call_raw("edit_project", revision=fl_rev0, command=bad_cmd)
        assert res.get("error"), f"DES-351 flow sibling mutation {bad_cmd['type']} must refuse: {res}"
    view = edit_project(
        backend,
        view,
        {
            "type": "apply_code_drafts",
            "layouts": [{"page_id": fl_pid, "size_id": fl_sid, "css": {"expected": fl_code0["css"], "text": fl_code0["css"].replace("#cc2222", "#22aa44")}}],
        },
    )
    anc_locked = str(uuid.uuid4())
    sp_tok_id = str(uuid.uuid4())
    col_style_id = str(uuid.uuid4())
    view = edit_project(
        backend,
        view,
        {
            "type": "add_colour_style",
            "style": {"id": col_style_id, "name": "Accent", "value": "#112233"},
        },
    )
    view = edit_project(
        backend,
        view,
        {
            "type": "update_design_tokens",
            "tokens": {
                "spacing": [{"id": sp_tok_id, "name": "Shift", "value": "90px"}],
                "radii": [],
                "shadows": [],
                "darkColours": [],
            },
        },
    )
    ak_html = f'<main><div class="p"><div id="ak" data-d="{anc_locked}" data-d-locked="true" class="ak">L</div></div></main>'
    ak_css = f'@keyframes pulse{{from{{background:var(--colour-{col_style_id})}}to{{background:#00ff00}}}}.p{{--shift:var(--token-shift);transform:translateX(var(--shift))}}.ak{{width:80px;height:60px;animation:pulse 1s paused}}'
    view, ak_pid, ak_sid = create_doc_boundary(backend, view, "DES351 GlobalAncKf", 400, 200, ak_html, ak_css)
    ak_rev = view["project"]["revision"]
    res_sp = backend.call_raw(
        "edit_project",
        revision=ak_rev,
        command={
            "type": "update_design_tokens",
            "tokens": {
                "spacing": [{"id": sp_tok_id, "name": "Shift", "value": "180px"}],
                "radii": [],
                "shadows": [],
                "darkColours": [],
            },
        },
    )
    assert res_sp.get("error"), f"DES-351 unhooked ancestor transform spacing token must refuse: {res_sp}"
    res_col = backend.call_raw(
        "edit_project",
        revision=ak_rev,
        command={
            "type": "update_colour_style",
            "style": {"id": col_style_id, "name": "Accent", "value": "#ee3344"},
        },
    )
    assert res_col.get("error"), f"DES-351 paused keyframe colour style must refuse: {res_col}"
    print("  [PASS] Suite 7: DES-351 CSS/HTML/ancestor/flow-sibling/keyframe lock refusals + warm-CEF verification")
    return view


def main() -> int:
    backend_exe = Path(os.environ.get("DESEGNOS_BACKEND", str(DEFAULT_BACKEND)))
    worker_exe = Path(os.environ.get("DESEGNOS_CEF_WORKER", str(DEFAULT_WORKER)))
    if not backend_exe.exists():
        print(f"Missing backend binary: {backend_exe}", file=sys.stderr)
        return 2
    if not worker_exe.exists():
        print(f"Missing CEF worker binary: {worker_exe}", file=sys.stderr)
        return 2

    t0 = time.monotonic()
    print(f"Running headless CEF shift-left oracle (100% real backend)\n  backend: {backend_exe}\n  cef:     {worker_exe}")
    with tempfile.TemporaryDirectory(prefix="desegnos-cef-oracle-", ignore_cleanup_errors=True) as tmp:
        tmp_path = Path(tmp)
        backend = BackendRpc(backend_exe, tmp_path / "backend")
        cef = None
        try:
            cef = CefWorker(worker_exe, tmp_path / "cef", width=800, height=975)
            view = backend.call("new_untitled_project", template="blank", appearance="light")
            view = suite_1_fills_and_patterns(backend, cef, view, tmp_path)
            view = suite_2_backdrop_filter_tokens(backend, cef, view)
            view = suite_3_svg_and_picture_mask(backend, cef, view)
            view = suite_4_dynamic_states_and_hover(backend, cef, view)
            view = suite_5_wrap_in_stack(backend, cef, view)
            suite_6_website_import_paint(cef, tmp_path)
            view = suite_7_des351_locked_class_and_tokens(backend, cef, view)
        finally:
            if cef is not None:
                cef.close()
            backend.close()
    print(f"ALL 7 REAL-BACKEND HEADLESS CEF ORACLE SUITES PASSED in {time.monotonic() - t0:.2f}s.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
