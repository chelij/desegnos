# SPDX-License-Identifier: LicenseRef-MITNC-1.0

import ctypes as c
import ctypes.util
import hashlib
import json
import math
import os
from pathlib import Path
import re
import sys
import time


class WindowAttributes(c.Structure):
    _fields_ = [
        ("x", c.c_int), ("y", c.c_int), ("width", c.c_int), ("height", c.c_int),
        ("border_width", c.c_int), ("depth", c.c_int), ("visual", c.c_void_p),
        ("root", c.c_ulong), ("window_class", c.c_int), ("bit_gravity", c.c_int),
        ("win_gravity", c.c_int), ("backing_store", c.c_int), ("backing_planes", c.c_ulong),
        ("backing_pixel", c.c_ulong), ("save_under", c.c_int), ("colormap", c.c_ulong),
        ("map_installed", c.c_int), ("map_state", c.c_int), ("all_event_masks", c.c_long),
        ("your_event_mask", c.c_long), ("do_not_propagate_mask", c.c_long),
        ("override_redirect", c.c_int), ("screen", c.c_void_p),
    ]


class CursorImage(c.Structure):
    _fields_ = [
        ("x", c.c_short), ("y", c.c_short),
        ("width", c.c_ushort), ("height", c.c_ushort),
        ("xhot", c.c_ushort), ("yhot", c.c_ushort),
        ("serial", c.c_ulong), ("pixels", c.POINTER(c.c_ulong)),
    ]


class ClientData(c.Union):
    _fields_ = [("bytes", c.c_char * 20), ("shorts", c.c_short * 10), ("longs", c.c_long * 5)]


class ClientMessage(c.Structure):
    _fields_ = [("type", c.c_int), ("serial", c.c_ulong), ("send_event", c.c_int),
        ("display", c.c_void_p), ("window", c.c_ulong), ("message_type", c.c_ulong),
        ("format", c.c_int), ("data", ClientData)]


class XEvent(c.Union):
    _fields_ = [("client", ClientMessage), ("padding", c.c_long * 24)]


def bind(library, name, result, arguments):
    fn = getattr(library, name)
    fn.restype = result
    fn.argtypes = arguments
    return fn


def main():
    display_name = os.environ.get("DISPLAY", "")
    match = re.fullmatch(r":(\d+)(?:\.\d+)?", display_name)
    if not match or int(match[1]) < 90 or display_name == os.environ.get("DESEGNOS_DESKTOP_DISPLAY"):
        raise RuntimeError("X11 input requires a separate guarded Xvfb display numbered 90 or higher")
    if os.environ.get("GDK_BACKEND") != "x11" or os.environ.get("WAYLAND_DISPLAY") or os.environ.get("WAYLAND_SOCKET"):
        raise RuntimeError("X11 input is restricted to the isolated X11 test session")
    request = json.loads(sys.stdin.read(32769))
    pid = request.get("pid")
    if type(pid) is not int or pid < 1:
        raise RuntimeError("An owned native application PID is required")
    process_dir = Path(f"/proc/{pid}")
    if process_dir.stat().st_uid != os.getuid():
        raise RuntimeError("The test application does not belong to this user")
    environment = process_dir.joinpath("environ").read_bytes().split(b"\0")
    if f"DISPLAY={display_name}".encode() not in environment or b"GDK_BACKEND=x11" not in environment:
        raise RuntimeError("The native application is not on the isolated display")

    names = {name: ctypes.util.find_library(name) for name in ("X11", "Xtst", "Xext")}
    if not all(names.values()):
        raise RuntimeError(f"Physical input needs system libX11, libXtst and libXext: {names}")
    x = c.CDLL(names["X11"])
    xt = c.CDLL(names["Xtst"])
    pointer, window, integer, ulong = c.c_void_p, c.c_ulong, c.c_int, c.c_ulong
    open_display = bind(x, "XOpenDisplay", pointer, [c.c_char_p])
    close_display = bind(x, "XCloseDisplay", integer, [pointer])
    root_window = bind(x, "XDefaultRootWindow", window, [pointer])
    default_screen = bind(x, "XDefaultScreen", integer, [pointer])
    display_width = bind(x, "XDisplayWidth", integer, [pointer, integer])
    display_height = bind(x, "XDisplayHeight", integer, [pointer, integer])
    intern_atom = bind(x, "XInternAtom", ulong, [pointer, c.c_char_p, integer])
    get_property = bind(x, "XGetWindowProperty", integer, [pointer, window, ulong, c.c_long, c.c_long, integer, ulong,
        c.POINTER(ulong), c.POINTER(integer), c.POINTER(ulong), c.POINTER(ulong), c.POINTER(c.POINTER(c.c_ubyte))])
    get_attributes = bind(x, "XGetWindowAttributes", integer, [pointer, window, c.POINTER(WindowAttributes)])
    get_transient = bind(x, "XGetTransientForHint", integer, [pointer, window, c.POINTER(window)])
    query_tree = bind(x, "XQueryTree", integer, [pointer, window, c.POINTER(window), c.POINTER(window),
        c.POINTER(c.POINTER(window)), c.POINTER(c.c_uint)])
    translate = bind(x, "XTranslateCoordinates", integer, [pointer, window, window, integer, integer,
        c.POINTER(integer), c.POINTER(integer), c.POINTER(window)])
    free = bind(x, "XFree", integer, [pointer])
    sync = bind(x, "XSync", integer, [pointer, integer])
    raise_window = bind(x, "XRaiseWindow", integer, [pointer, window])
    set_focus = bind(x, "XSetInputFocus", integer, [pointer, window, integer, ulong])
    string_to_keysym = bind(x, "XStringToKeysym", ulong, [c.c_char_p])
    keysym_to_code = bind(x, "XKeysymToKeycode", c.c_ubyte, [pointer, ulong])
    code_to_keysym = bind(x, "XkbKeycodeToKeysym", ulong, [pointer, c.c_ubyte, integer, integer])
    query_extension = bind(xt, "XTestQueryExtension", integer, [pointer, c.POINTER(integer), c.POINTER(integer), c.POINTER(integer), c.POINTER(integer)])
    motion = bind(xt, "XTestFakeMotionEvent", integer, [pointer, integer, integer, integer, ulong])
    button = bind(xt, "XTestFakeButtonEvent", integer, [pointer, c.c_uint, integer, ulong])
    key = bind(xt, "XTestFakeKeyEvent", integer, [pointer, c.c_uint, integer, ulong])
    shape_extents = bind(c.CDLL(names["Xext"]), "XShapeQueryExtents", integer,
        [pointer, window] + ([c.POINTER(integer)] * 3 + [c.POINTER(c.c_uint)] * 2) * 2)
    display = open_display(display_name.encode())
    if not display:
        raise RuntimeError("Cannot connect to the isolated Xvfb display")
    pressed = False
    pressed_button = 1
    modifiers_down = []
    try:
        extension = [integer() for _ in range(4)]
        if not query_extension(display, *[c.byref(value) for value in extension]):
            raise RuntimeError("The isolated Xvfb server does not support XTEST")
        root = root_window(display)
        screen = default_screen(display)
        atom = intern_atom(display, b"_NET_WM_PID", 1)
        if not atom:
            raise RuntimeError("The native application has not published its X11 PID")

        def pid_for(wid):
            actual, fmt, count, after = ulong(), integer(), ulong(), ulong()
            data = c.POINTER(c.c_ubyte)()
            get_property(display, wid, atom, 0, 1, 0, 0, c.byref(actual), c.byref(fmt), c.byref(count), c.byref(after), c.byref(data))
            try:
                return c.cast(data, c.POINTER(ulong))[0] if data and fmt.value == 32 and count.value == 1 else None
            finally:
                if data:
                    free(data)

        def children(wid):
            found_root, parent, values, count = window(), window(), c.POINTER(window)(), c.c_uint()
            if not query_tree(display, wid, c.byref(found_root), c.byref(parent), c.byref(values), c.byref(count)):
                return []
            try:
                return [values[index] for index in range(min(count.value, 512))]
            finally:
                if values:
                    free(values)

        def title_for(wid):
            name_atom = intern_atom(display, b"_NET_WM_NAME", 1) or intern_atom(display, b"WM_NAME", 1)
            actual, fmt, count, after = ulong(), integer(), ulong(), ulong()
            data = c.POINTER(c.c_ubyte)()
            get_property(display, wid, name_atom, 0, 1024, 0, 0, c.byref(actual), c.byref(fmt), c.byref(count), c.byref(after), c.byref(data))
            try:
                return c.string_at(data, count.value).decode("utf8", "replace") if data and fmt.value == 8 else ""
            finally:
                if data:
                    free(data)

        def metadata(wid):
            attributes = WindowAttributes()
            if not get_attributes(display, wid, c.byref(attributes)) or attributes.map_state != 2 or attributes.window_class != 1:
                return None
            px, py, child = integer(), integer(), window()
            if not translate(display, wid, root, 0, 0, c.byref(px), c.byref(py), c.byref(child)):
                return None
            transient = window()
            get_transient(display, wid, c.byref(transient))
            return {"id": wid, "pid": pid_for(wid), "title": title_for(wid), "mapped": True,
                "transientFor": transient.value or None, "x": px.value, "y": py.value,
                "width": attributes.width, "height": attributes.height}

        def visible_child(wid):
            item = metadata(wid)
            if item is None:
                return None
            item["hostBounds"] = [item[key] for key in ("x", "y", "width", "height")]
            shaped, sx, sy, sw, sh = integer(), integer(), integer(), c.c_uint(), c.c_uint()
            clip = (integer(), integer(), integer(), c.c_uint(), c.c_uint())
            if shape_extents(display, wid, c.byref(shaped), c.byref(sx), c.byref(sy), c.byref(sw),
                    c.byref(sh), *[c.byref(field) for field in clip]) and shaped.value:
                item.update(x=item["x"]+sx.value, y=item["y"]+sy.value, width=sw.value, height=sh.value)
            return item

        source_pid = request.get("sourcePid")
        if source_pid is not None:
            source_dir = Path(f"/proc/{source_pid}")
            if type(source_pid) is not int or source_pid < 1 or source_dir.stat().st_uid != os.getuid():
                raise RuntimeError("An owned drag source PID is required")
            source_env = source_dir.joinpath("environ").read_bytes().split(b"\0")
            if f"DISPLAY={display_name}".encode() not in source_env or b"GDK_BACKEND=x11" not in source_env:
                raise RuntimeError("The drag source must use the same isolated X11 display")
            if request.get("action") != "drag":
                raise RuntimeError("A second process is allowed only for file dragging")
        sources = []
        pending = [(wid, 0) for wid in children(root)]
        owned = []
        visited = 0
        while pending and visited < 1024:
            wid, depth = pending.pop()
            visited += 1
            item = metadata(wid)
            if item and item["pid"] == pid and item["width"] > 100 and item["height"] > 100:
                owned.append(item)
            if item and item["pid"] == source_pid and item["width"] > 100 and item["height"] > 100:
                sources.append(item)
            if depth < 6:
                pending.extend((child, depth + 1) for child in children(wid))
        if not owned:
            raise RuntimeError(f"No mapped X11 window belongs to native application {pid}")
        requested_window = request.get("windowId")
        if requested_window is not None and not any(item["id"] == requested_window for item in owned):
            raise RuntimeError("The requested window is not a mapped window owned by the test app")
        target = next(item for item in owned if item["id"] == requested_window) if requested_window is not None else max(owned, key=lambda item: item["width"] * item["height"])
        result = {"display": display_name, "pid": pid, "window": target, "windows": owned, "children": [item for wid in children(target["id"]) if (item := visible_child(wid)) is not None], "libraries": names,
            "screen": {"width": display_width(display, screen), "height": display_height(display, screen)},
            "xtest": {"major": extension[2].value, "minor": extension[3].value}}
        action = request.get("action", "inspect")
        if action == "inspect":
            print(json.dumps(result))
            return
        if action == "activate":
            active = request.get("active")
            if type(active) is not bool:
                raise RuntimeError("Activation must be a boolean")
            set_focus(display, target["id"] if active else root, 2, 0)
            sync(display, 0)
            print(json.dumps(result))
            return
        if action == "resize":
            width, height = request.get("width"), request.get("height")
            if not (
                type(width) is int and 320 <= width <= result["screen"]["width"] - target["x"]
                and type(height) is int and 240 <= height <= result["screen"]["height"] - target["y"]
            ):
                raise RuntimeError("Resize must stay inside the isolated screen")
            resize = bind(x, "XResizeWindow", integer, [pointer, window, c.c_uint, c.c_uint])
            resize(display, target["id"], width, height)
            sync(display, 0)
            print(json.dumps(result))
            return
        if action == "close":
            event = XEvent()
            event.client.type = 33
            event.client.display = display
            event.client.window = target["id"]
            event.client.message_type = intern_atom(display, b"WM_PROTOCOLS", 0)
            event.client.format = 32
            event.client.data.longs[0] = intern_atom(display, b"WM_DELETE_WINDOW", 0)
            send_event = bind(x, "XSendEvent", integer, [pointer, window, integer, c.c_long, c.POINTER(XEvent)])
            if not send_event(display, target["id"], 0, 0, c.byref(event)):
                raise RuntimeError("The owned native window rejected its Close protocol")
            sync(display, 0)
            print(json.dumps(result))
            return
        if action not in ("move", "click", "drag", "wheel", "key", "text", "hoverSweep"):
            raise RuntimeError("Unsupported isolated native input action")

        def point(value, bounds=target):
            if not isinstance(value, dict) or not all(type(value.get(axis)) in (int, float) and math.isfinite(value[axis]) for axis in ("x", "y")):
                raise RuntimeError("A finite physical X11 point is required")
            px, py = round(value["x"]), round(value["y"])
            if not (bounds["x"] <= px < bounds["x"] + bounds["width"] and bounds["y"] <= py < bounds["y"] + bounds["height"]):
                raise RuntimeError(f"Refusing input outside the owned test window: {(px, py)}; {target}")
            if not (0 <= px < result["screen"]["width"] and 0 <= py < result["screen"]["height"]):
                raise RuntimeError("Refusing input outside the isolated screen")
            return px, py

        if source_pid is not None and len(sources) != 1:
            raise RuntimeError("File dragging requires one unambiguous mapped source window")
        source_window = sources[0] if source_pid is not None else target
        positions = [point(request["point"])] if action in ("move", "click", "wheel") else [point(request["from"], source_window), point(request["to"])] if action == "drag" else []
        if action == "hoverSweep":
            sweep = request.get("steps")
            dwell = request.get("dwellMs", 120)
            if source_pid is not None or not isinstance(sweep, list) or not 2 <= len(sweep) <= 32 or type(dwell) is not int or not 40 <= dwell <= 250:
                raise RuntimeError("A hover sweep needs bounded steps inside the owned test window")
            sample_at = point(request.get("samplePixel"))
            sweep = [(point(step.get("point")), step.get("rgb")) for step in sweep]
            if any(not isinstance(rgb, list) or len(rgb) != 3 or any(type(c) is not int or not 0 <= c <= 255 for c in rgb) for _, rgb in sweep):
                raise RuntimeError("Each hover step needs an expected RGB")
        if "path" in request:
            path = request["path"]
            if action != "drag" or source_pid is not None or not isinstance(path, list) or not 3 <= len(path) <= 500:
                raise RuntimeError("A drawn path needs 3 to 500 points in the owned test window")
            positions = [point(value) for value in path]
        release_at = None
        if "releaseAt" in request:
            if action != "drag" or source_pid is not None:
                raise RuntimeError("A release point requires an owned-window drag")
            release_at = point(request["releaseAt"])
        if request.get("preserveFocus"):
            if action != "key":
                raise RuntimeError("Preserving focus is only supported for keyboard input")
            get_focus = bind(x, "XGetInputFocus", integer, [pointer, c.POINTER(window), c.POINTER(integer)])
            focused, revert = window(), integer()
            get_focus(display, c.byref(focused), c.byref(revert))
            if focused.value != target["id"] and focused.value not in children(target["id"]):
                raise RuntimeError("Keyboard focus is outside the owned test window")
        else:
            raise_window(display, target["id"])
            set_focus(display, target["id"], 2, 0)
        if source_pid is not None:
            raise_window(display, source_window["id"])
            set_focus(display, source_window["id"], 2, 0)
        focus_child = request.get("focusChild")
        if focus_child is not None:
            child_bounds = next((item for item in result["children"] if item["id"] == focus_child), None)
            if action != "key" or child_bounds is None or min(child_bounds["width"], child_bounds["height"]) < 80:
                raise RuntimeError("Only a mapped embedded canvas of the owned window may receive a fixture key")
            set_focus(display, focus_child, 2, 0)
        sync(display, 0)
        hold_zoom = request.get("holdZoom", False)
        hold_pan = request.get("holdPan", False)
        if type(hold_zoom) is not bool or type(hold_pan) is not bool or hold_zoom and hold_pan or (hold_zoom or hold_pan) and (action not in ("drag","click") or source_pid is not None):
            raise RuntimeError("Holding Space or Z requires an owned canvas click or drag")
        if positions:
            if not motion(display, screen, *positions[0], 0):
                raise RuntimeError("XTEST refused pointer motion")
            sync(display, 0)
            time.sleep(0.04)
        modifiers = request.get("modifiers", [])
        if not isinstance(modifiers, list) or len(set(modifiers)) != len(modifiers) or any(item not in ("Control", "Shift", "Alt") for item in modifiers):
            raise RuntimeError("Unsupported keyboard modifier")
        for modifier in modifiers:
            code = keysym_to_code(display, string_to_keysym((modifier + "_L").encode()))
            if not code or not key(display, code, 1, 0):
                raise RuntimeError("XTEST refused the keyboard modifier")
            modifiers_down.append(code)
        if hold_zoom or hold_pan:
            code=keysym_to_code(display,string_to_keysym(b"z" if hold_zoom else b"space"))
            if not code or not key(display,code,1,0):
                raise RuntimeError("XTEST refused the held canvas key")
            modifiers_down.append(code)
            sync(display,0)
            time.sleep(0.06)
        probe = request.get("panProbe")
        sample_pan = None
        if probe is not None:
            if action != "drag" or source_pid is not None or not isinstance(probe, dict):
                raise RuntimeError("A pan probe requires an owned canvas drag")
            canvas_id, scan_y, color = (probe.get(key) for key in ("canvasId", "y", "color"))
            if (canvas_id not in children(target["id"])
                    or type(scan_y) is not int or not target["y"] <= scan_y < target["y"] + target["height"]
                    or type(color) is not int or not 0 <= color <= 0xffffff):
                raise RuntimeError("Invalid owned canvas scanline")
            captures = result["panSamples"] = []
            get_image = bind(x, "XGetImage", pointer,
                [pointer, window, integer, integer, c.c_uint, c.c_uint, ulong, integer])
            get_pixel = bind(x, "XGetPixel", ulong, [pointer, integer, integer])
            destroy_image = bind(x, "XDestroyImage", integer, [pointer])

            def sample_pan():
                before = visible_child(canvas_id)
                if before is None or not before["y"] <= scan_y < before["y"] + before["height"]:
                    return
                left = max(target["x"], before["x"])
                right = min(target["x"] + target["width"], before["x"] + before["width"])
                if right <= left:
                    return
                picture = get_image(display, root, left, scan_y, right-left, 1, 0xffffffff, 2)
                if not picture:
                    return
                try:
                    marker = next((index+left for index in range(right-left)
                                   if get_pixel(picture, index, 0) & 0xffffff == color), None)
                finally:
                    destroy_image(picture)
                if before == visible_child(canvas_id):
                    captures.append([before["x"], marker])

        probe_cursor = request.get("cursorProbe", False)
        if type(probe_cursor) is not bool or probe_cursor and action not in ("move", "drag"):
            raise RuntimeError("Cursor sampling is restricted to owned pointer tests")
        probe_cursor_paint = request.get("cursorPaint", False)
        if type(probe_cursor_paint) is not bool or probe_cursor_paint and not probe_cursor:
            raise RuntimeError("Painted cursor sampling needs an owned cursor probe")
        if probe_cursor_paint:
            from PIL import ImageGrab

            def cursor_paint(point):
                px, py = point
                pixels = ImageGrab.grab(
                    bbox=(px - 13, py - 13, px + 13, py + 13), xdisplay=display_name
                ).convert("RGB").getdata()
                ink = [i for i, color in enumerate(pixels) if max(color) <= 28]
                return {
                    "ink": len(ink),
                    "offset": [sum(i % 26 - 13 + 0.5 for i in ink) / max(len(ink), 1),
                               sum(i // 26 - 13 + 0.5 for i in ink) / max(len(ink), 1)],
                    "halo": sum(min(pixel) >= 245 for pixel in pixels),
                }
        if probe_cursor:
            library = ctypes.util.find_library("Xfixes")
            if not library:
                raise RuntimeError("Cursor sampling needs libXfixes")
            xfixes = c.CDLL(library)
            cursor_image = bind(xfixes, "XFixesGetCursorImage", c.POINTER(CursorImage), [pointer])

            def cursor_signature():
                image = cursor_image(display)
                if not image:
                    raise RuntimeError("The isolated display did not report its cursor")
                try:
                    im = image.contents
                    count = im.width * im.height
                    if not 1 <= count <= 1024 * 1024:
                        raise RuntimeError("Unexpected cursor size on the isolated display")
                    pixels = c.string_at(im.pixels, count * c.sizeof(ulong))
                    return [im.width, im.height, im.xhot, im.yhot, hashlib.sha256(pixels).hexdigest()]
                finally:
                    free(image)

            time.sleep(0.15)
            result["hoverCursor"] = cursor_signature()
            if probe_cursor_paint:
                result["hoverCursorPaint"] = cursor_paint(positions[0])

        down_pixel = request.get("mouseDownPixel")
        if down_pixel is not None:
            if action != "click":
                raise RuntimeError("Mouse-down sampling needs an owned window click")
            down_pixel = point(down_pixel)
        release_pixels = request.get("mouseReleasePixels")
        if release_pixels is not None:
            if action != "drag" or source_pid is not None or not isinstance(release_pixels, list) or not 2 <= len(release_pixels) <= 32:
                raise RuntimeError("Release sampling needs 2–32 points in an owned canvas drag")
            release_pixels = [point(pixel) for pixel in release_pixels]
        if down_pixel is not None or release_pixels is not None or action == "hoverSweep":
            get_image = bind(x, "XGetImage", pointer,
                [pointer, window, integer, integer, c.c_uint, c.c_uint, ulong, integer])
            get_pixel = bind(x, "XGetPixel", ulong, [pointer, integer, integer])
            destroy_image = bind(x, "XDestroyImage", integer, [pointer])

        def sample_pixel(position):
            picture = get_image(display, root, *position, 1, 1, 0xffffffff, 2)
            if not picture:
                raise RuntimeError("Could not read the owned window pixel")
            try:
                rgb = get_pixel(picture, 0, 0)
                return [(rgb >> shift) & 255 for shift in (16, 8, 0)]
            finally:
                destroy_image(picture)

        if action == "hoverSweep":
            results = result["hoverSamples"] = []
            for position, expected in sweep:
                started = time.monotonic()
                if not motion(display, screen, *position, 0):
                    raise RuntimeError("XTEST refused hover motion")
                sync(display, 0)
                first_match = None
                actual = sample_pixel(sample_at)
                while (time.monotonic() - started) * 1000 < dwell:
                    actual = sample_pixel(sample_at)
                    if first_match is None and all(abs(a - b) <= 3 for a, b in zip(actual, expected)):
                        first_match = round((time.monotonic() - started) * 1000, 1)
                    time.sleep(0.002)
                results.append({"rgb": actual, "expected": expected, "latencyMs": first_match})
        if action in ("click", "drag"):
            count = request.get("count", 1) if action == "click" else 1
            if type(count) is not int or not 1 <= count <= 2:
                raise RuntimeError("Only one click or a bounded double-click is allowed")
            pressed_button = request.get("button", 1)
            if pressed_button not in (1, 2, 3) or action == "drag" and (pressed_button not in (1, 2) or (source_pid is not None and pressed_button != 1)):
                raise RuntimeError("Only primary/middle dragging or three-button clicks are allowed")
            if type(request.get("cancelDrag", False)) is not bool:
                raise RuntimeError("Invalid drag cancellation flag")
            for index_click in range(count):
                if not button(display, pressed_button, 1, 0):
                    raise RuntimeError("XTEST refused the pointer press")
                pressed = True
                sync(display, 0)
                press_ms = request.get("pressMs", 40)
                if type(press_ms) is not int or not 40 <= press_ms <= 250:
                    raise RuntimeError("Invalid pointer press duration")
                time.sleep(press_ms / 1000)
                if down_pixel is not None:
                    result["mouseDownPixel"] = sample_pixel(down_pixel)
                if action == "drag":
                    if sample_pan is not None:
                        sample_pan()
                    drag_steps = 2 if "path" in request else 24 if source_pid is not None else 8
                    for start, end in zip(positions, positions[1:]):
                        for index in range(1, drag_steps + 1):
                            px = round(start[0] + (end[0] - start[0]) * index / drag_steps)
                            py = round(start[1] + (end[1] - start[1]) * index / drag_steps)
                            if not motion(display, screen, px, py, 0):
                                raise RuntimeError("XTEST refused drag motion")
                            sync(display, 0)
                            time.sleep(0.025 if source_pid is not None else 0.012)
                            if sample_pan is not None:
                                sample_pan()
                    if request.get("cancelDrag", False):
                        code = keysym_to_code(display, string_to_keysym(b"Escape"))
                        key(display, code, 1, 0); key(display, code, 0, 0); sync(display, 0)
                        time.sleep(0.04)
                    hold = request.get("hold", 0)
                    if type(hold) is not int or not 0 <= hold <= 2000:
                        raise RuntimeError("Invalid drag hold")
                    time.sleep(hold / 1000)
                    if probe_cursor:
                        time.sleep(0.15)
                        result["dragCursor"] = cursor_signature()
                    if probe_cursor_paint:
                        result["dragCursorPaint"] = cursor_paint(positions[-1])

                if release_pixels is not None:
                    result["beforeRelease"] = [sample_pixel(p) for p in release_pixels]
                if release_at is not None and not motion(display, screen, *release_at, 0):
                    raise RuntimeError("XTEST refused the final drag motion")
                button(display, pressed_button, 0, 0)
                pressed = False
                sync(display, 0)
                if release_pixels is not None:
                    samples = result["afterRelease"] = []
                    # Sample more often than CEF presents, starting at mouse-up.
                    deadline = time.monotonic() + 0.4
                    while time.monotonic() < deadline:
                        samples.append([sample_pixel(p) for p in release_pixels])
                        time.sleep(0.002)
                if index_click + 1 < count:
                    time.sleep(0.06)
        if action == "wheel":
            count, direction = request.get("count", 1), request.get("direction")
            if type(count) is not int or not 1 <= count <= 20 or direction not in ("up", "down"):
                raise RuntimeError("Only bounded owned-window wheel input is allowed")
            for _ in range(count):
                number = 4 if direction == "up" else 5
                button(display, number, 1, 0)
                button(display, number, 0, 0)
                sync(display, 0)
                time.sleep(0.02)
        if action == "key":
            name, count = request.get("key"), request.get("count", 1)
            if name not in ("Left", "Right", "Up", "Down", "Home", "End", "Escape", "Return", "Tab", "L", "K", "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "M", "P", "W", "T", "U", "X", "V", "R", "Q", "Z", "Y", "S", "N", "O", "bracketleft", "bracketright", "equal", "minus", "slash", "apostrophe", "semicolon", "comma", "period", "grave", "backslash", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "Page_Down", "Page_Up", "F1", "F2", "F10", "space", "Delete", "BackSpace") or type(count) is not int or not 1 <= count <= 20:
                raise RuntimeError("Only bounded navigation and file-picker key sequences are allowed")
            code = keysym_to_code(display, string_to_keysym(name.encode()))
            if not code:
                raise RuntimeError(f"No X11 keycode for {name}")
            for _ in range(count):
                if not key(display, code, 1, 0) or not key(display, code, 0, 0):
                    raise RuntimeError("XTEST refused the keyboard sequence")
            for code in reversed(modifiers_down):
                key(display, code, 0, 0)
            modifiers_down.clear()
        if action == "text":
            text = request.get("text")
            if not isinstance(text, str) or not 1 <= len(text) <= 4096 or any(ord(char) < 32 or ord(char) > 126 for char in text):
                raise RuntimeError("Only bounded printable ASCII native text input is allowed")
            shift = keysym_to_code(display, string_to_keysym(b"Shift_L"))
            for char in text:
                symbol = ord(char)
                code = keysym_to_code(display, symbol)
                if not code:
                    raise RuntimeError(f"No X11 keycode for {char!r}")
                shifted = code_to_keysym(display, code, 0, 0) != symbol
                if shifted and code_to_keysym(display, code, 0, 1) != symbol:
                    raise RuntimeError(f"The isolated keyboard map cannot type {char!r}")
                if shifted:
                    key(display, shift, 1, 0)
                    modifiers_down.append(shift)
                if not key(display, code, 1, 0) or not key(display, code, 0, 0):
                    raise RuntimeError("XTEST refused native text input")
                if shifted:
                    key(display, shift, 0, 0)
                    modifiers_down.clear()
        sync(display, 0)
        if focus_child is not None:
            time.sleep(0.07)
            set_focus(display, target["id"], 2, 0)
            sync(display, 0)
        result["action"] = action
        print(json.dumps(result))
    finally:
        if pressed:
            button(display, pressed_button, 0, 0)
            sync(display, 0)
        for code in reversed(modifiers_down):
            key(display, code, 0, 0)
        if modifiers_down:
            sync(display, 0)
        close_display(display)


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
