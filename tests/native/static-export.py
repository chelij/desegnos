"""Exercise the native export RPC under private Xvfb and XDG storage."""

import base64
import json
import os
import subprocess
import sys
import uuid
from pathlib import Path

from PIL import Image, ImageChops

assert int(os.environ["DISPLAY"].lstrip(":").split(".")[0]) >= 90
assert os.environ["DISPLAY"] != os.environ["DESEGNOS_DESKTOP_DISPLAY"]
evidence, backend, font = map(Path, sys.argv[1:])
assert evidence.resolve() != Path.home().resolve()
for variable in ("DESEGNOS_DATA_DIR", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"):
    private = Path(os.environ[variable]).resolve(strict=True)
    assert private.is_relative_to(evidence.resolve()) and private.stat().st_mode & 0o077 == 0, variable
destination = evidence / "exports"
destination.mkdir()
projects = evidence / "projects"
projects.mkdir()
font_data = base64.b64encode(font.read_bytes()).decode()
css = f"""
@font-face {{ font-family: CaptureFont; src: url(data:font/ttf;base64,{font_data}); }}
html,body {{ margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden; }}
body {{ display: grid; grid-template-columns: 1fr 1fr; background: #117540; color: #fff; font: 22px CaptureFont; }}
section {{ display: flex; justify-content: center; align-items: center; background: #2359ac; filter: brightness(.85); }}
@keyframes still {{ from {{ opacity: .6; }} to {{ opacity: 1; }} }}
strong {{ animation: still 1s -.5s paused both; }}
.ready body {{ background: #913150; }}
"""
html = '<!doctype html><html><head><meta charset="utf-8"></head><body><section><strong>Layout and type</strong></section></body></html>'
js = "document.documentElement.classList.add('ready');"
serial = 0
with subprocess.Popen([str(backend), "--gpui-backend"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as proc:
    def call(command, /, **args):
        global serial
        serial += 1
        proc.stdin.write(json.dumps(dict(id=serial,command=command,args=args))+"\n")
        proc.stdin.flush()
        result = json.loads(proc.stdout.readline())
        if result.get("error"):
            raise RuntimeError(f"{command}: {result['error']}")
        return result.get("value")

    def create(view, name, output, width, height, x, path, code=None):
        page = dict(id=str(uuid.uuid4()), name=name, path=path, included=True, output=output,
                    sizes=[dict(id=str(uuid.uuid4()), label="Base", kind="page", x=x, y=0,
                                width=width, height=height)],
                    background="#ffffff", elements=[])
        if code is not None:
            page["code"] = code
        return call("edit_project", revision=view["project"]["revision"],
                    command=dict(type="create_boundary", page=page, moves=[], reference=[]))

    def execute_export(view, name):
        save = call("save_untitled_project", name=name, path=str(projects / f"{name}.desegnos"))
        assert save["status"] == "saved"
        view = save["workspace"]
        out = call("prepare_export", projectId=view["project"]["id"],
                   revision=view["project"]["revision"], pageIds=[], preview=False,
                   destination=str(destination))
        assert out["status"] == "ready", out
        assert "result" in out, out
        print(name, out["result"], out.get("warnings"), flush=True)
        (evidence / f"{name}.json").write_text(json.dumps(out, indent=2))
        return out

    call("set_project_location", path=str(projects))
    view = call("new_untitled_project", template="blank", appearance="light")
    view = create(view, "Large image", "image", 6400, 5200, 0, "/")
    fallback = execute_export(view, "fallback")
    assert any("built-in renderer" in w and "too large" in w for w in fallback["warnings"])
    view = call("new_untitled_project", template="blank", appearance="light")
    code = dict(html=html, css=css, js=js)
    view = create(view, "Social card", "image", 320, 180, 0, "/", code)
    view = create(view, "First slide", "slide", 320, 180, 355, "/first", code)
    slide2 = dict(html=html, css=css.replace("#2359ac", "#d99018"), js=js)
    view = create(view, "Second slide", "slide", 240, 160, 710, "/second", slide2)
    website = dict(html=html, css=css.replace("#2359ac", "#069a32"),
                   js="document.documentElement.classList.add('website-only');")
    view = create(view, "Website", "webpage", 320, 180, 990, "/website", website)
    mixed = execute_export(view, "mixed")
    assert not any("built-in renderer" in w for w in mixed["warnings"]), mixed["warnings"]
    proc.stdin.write(json.dumps(dict(id=serial+1,command="__quit"))+"\n")
    proc.stdin.flush()
    assert proc.wait(timeout=15) == 0

# Extract the embedded images rather than rasterizing the PDF a second time.
output = Path(mixed["result"]["path"])
subprocess.run(
    ["pdfimages", "-png", str(output / "slides.pdf"), str(evidence / "page")],
    check=True,
    timeout=10,
)
with Image.open(output / "social-card.png") as image, Image.open(evidence / "page-000.png") as slide:
    assert image.size == slide.size == (320, 180)
    assert ImageChops.difference(image.convert("RGB"), slide.convert("RGB")).getbbox() is None
    assert image.getpixel((280, 90))[:3] == (145, 49, 80), "Authored JavaScript did not run"
    assert image.getpixel((30, 10))[:3] == (30, 76, 146), "Authored CSS filter did not render"
with Image.open(evidence / "page-001.png") as slide:
    assert slide.size == (240, 160)
    assert slide.getpixel((30, 10))[:3] == (184, 122, 20), "Second slide is missing its own styles"
with Image.open(Path(fallback["result"]["path"]) / "large-image.png") as image:
    assert image.size == (6400, 5200)
assert '<link rel="stylesheet" href="website.css">' in (output / "website.html").read_text()
assert "website-only" in next((output / "scripts").glob("*.js")).read_text()
print("Verified authored PNG, exact PDF image parity, slide order, website bundle, and large-page fallback.")
