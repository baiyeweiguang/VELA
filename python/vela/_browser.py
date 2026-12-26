"""Offline playback shared with the standalone CLI's embedded visual check."""

import math
import re
import shutil
from contextlib import contextmanager
from io import BytesIO

if __package__:
    from .common.errors import VelaError
else:
    # The standalone CLI needs only the optional render dependencies.
    class VelaError(RuntimeError):
        def __init__(self, at, message, code):
            super().__init__(message)


URL = "https://vela.invalid/frame.svg"
CSP = (
    "default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; "
    "img-src data:; font-src data:; base-uri 'none'; form-action 'none'"
)

# Keep the document unchanged when mapping the parsed XML tree to Chromium's
# light DOM. A data attribute on every node would affect CSS and <use> instances.
_INIT = """async ([w,h,trace = true]) => {
    const s = document.documentElement;
    s.setAttribute("width",w);
    s.setAttribute("height",h);
    s.pauseAnimations();
    await document.fonts.ready;
    const animations = document.getAnimations();
    for (const a of animations) a.pause();
    await Promise.all(animations.map(a=>a.ready));
    if (trace) return [...document.querySelectorAll("*")].map(n=>n.nodeName);
}"""
_SEEK = """t => {
    const s = document.documentElement;
    s.setCurrentTime(t);
    for (const a of document.getAnimations()) {a.pause(); a.currentTime = t*1000;}
    // Flush layout synchronously. Chromium suppresses requestAnimationFrame
    // callbacks when script execution is disabled on the page.
    s.getBoundingClientRect();
    return s.getCurrentTime();
}"""

_HIDE = """indices => {
    const all = document.querySelectorAll("*");
    return indices.map(i => {
        const e=all[i], old=e.getAttribute("style");
        e.style.setProperty("opacity","0","important");
        return [i,old];
    });
}"""
_RESTORE = """states => {
    const all = document.querySelectorAll("*");
    for (const [i,old] of states) {
        if(old===null) all[i].removeAttribute("style"); else all[i].setAttribute("style",old);
    }
}"""


def viewport_size(attrs, width, height):
    def px(s):
        return (
            float(s.removesuffix("px"))
            if re.fullmatch(r"(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:px)?", s)
            else None
        )

    view = re.split(r"[\s,]+", attrs.get("viewBox", "").strip())
    vw, vh = (float(view[2]), float(view[3])) if len(view) == 4 else (300, 150)
    w, h = px(attrs.get("width", "")), px(attrs.get("height", ""))
    if not all(math.isfinite(x) and x > 0 for x in (vw, vh)):
        raise ValueError("viewBox width and height must be finite positive numbers")
    if not w and h:
        w = h * vw / vh
    if not h and w:
        h = w * vh / vw
    w, h = w or vw, h or vh
    ratio = w / h
    if not math.isfinite(ratio) or ratio <= 0:
        raise ValueError("Invalid canvas aspect ratio")
    W = width if width is not None else height * ratio if height is not None else w
    H = height if height is not None else width / ratio if width is not None else h
    _check_size(W, H)
    return round(W), round(H)


def _check_size(width, height):
    if not (1 <= width <= 8192 and 1 <= height <= 8192 and width * height <= 16_777_216):
        raise ValueError("Output width and height must each be between 1 and 8192, with at most 16,777,216 pixels in total")


def _delta(a, b):
    from PIL import ImageChops

    # Premultiply to discount hidden RGB while retaining white-on-transparent motion.
    r, g, blue, alpha = ImageChops.difference(a.convert("RGBa"), b.convert("RGBa")).split()
    return ImageChops.lighter(ImageChops.lighter(r, g), ImageChops.lighter(blue, alpha))


def _count(mask):
    return mask.histogram()[255]


def _screenshot(page, seconds, playheads):
    actual = page.evaluate(_SEEK, seconds)
    if playheads is not None:
        playheads.append(actual)
    return page.screenshot(type="png", omit_background=True)


def _rgba(data):
    from PIL import Image

    return Image.open(BytesIO(data)).convert("RGBA")


def _capture(page, seconds, playheads=None):
    return _rgba(_screenshot(page, seconds, playheads))


def _open_page(browser, svg, size, log, mapping):
    page = browser.new_page(
        viewport={"width": size[0], "height": size[1]},
        service_workers="block",
        java_script_enabled=False,
        accept_downloads=False,
    )
    page.set_default_timeout(15000)
    page.on("pageerror", log)
    page.on("console", lambda m: log(m.text) if m.type == "error" else None)

    def serve(route):
        if route.request.url == URL and route.request.is_navigation_request() and route.request.frame == page.main_frame:
            route.fulfill(
                body=svg, content_type="image/svg+xml", headers={"Content-Security-Policy": CSP}
            )
        else:
            route.abort()

    page.route("**/*", serve)
    page.goto(URL, wait_until="load")
    names = page.evaluate(_INIT, [*size, mapping is not None])
    if mapping is not None and names != [node.name for node in mapping.nodes]:
        raise VelaError(0, "The browser DOM differs from the compiled tree. Source lookup stopped", "E_RENDER")
    return page


@contextmanager
def playback(documents, size, mapping=None, opener=_open_page):
    """One browser per operation, one isolated page per document for all seeks."""
    try:
        from PIL import Image
        from playwright.sync_api import Error, sync_playwright
    except ImportError as exc:
        raise VelaError(0, "Rendering requires vela-svg[render] and Chromium", "E_RENDER") from exc
    messages = []

    def log(line):
        if len(messages) < 20:
            messages.append(str(line)[:500])

    try:
        with sync_playwright() as runner:
            browser = runner.chromium.launch(
                executable_path=shutil.which("chromium") or shutil.which("chromium-browser"),
                args=["--disable-partial-raster", "--force-color-profile=srgb", "--hide-scrollbars"],
            )
            try:
                pages = [opener(browser, svg, size, log, mapping) for svg in documents]
                yield pages, dict(browser=browser.version, scripts=False, external_resources=False,
                                  browser_messages=messages)
            finally:
                browser.close()
    except Error as exc:
        raise VelaError(0, f"Chromium rendering failed ({exc})", "E_RENDER") from exc
