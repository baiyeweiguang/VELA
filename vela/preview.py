"""Optional offline SVG playback and source attribution in a fresh Chromium context."""

from __future__ import annotations

import hashlib
import math
import re
import shutil
from collections import defaultdict
from io import BytesIO
from urllib.parse import unquote

from .common.errors import VelaError
from .svg.model import SVG, Element
from .svg.references import References

URL = "https://vela.invalid/frame.svg"
CSP = (
    "default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; "
    "img-src data:; font-src data:; base-uri 'none'; form-action 'none'"
)
MOTION = {"animate", "set", "animateMotion", "animateTransform"}

# Keep the document unchanged when mapping the parsed XML tree to Chromium's
# light DOM. A data attribute on every node would affect CSS and <use> instances.
_INIT = """async ([w,h]) => {
    const s = document.documentElement;
    s.setAttribute("width",w);
    s.setAttribute("height",h);
    s.pauseAnimations();
    await document.fonts.ready;
    const animations = document.getAnimations();
    for (const a of animations) a.pause();
    await Promise.all(animations.map(a=>a.ready));
    return [...document.querySelectorAll("*")].map(n=>n.nodeName);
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
_BOXES = """() => {
    const boxes = [];
    const all = document.querySelectorAll("*");
    for(let i=0;i<all.length;i++){
        const e = all[i];
        if (!(e instanceof SVGGraphicsElement) || e.closest('defs,mask,clipPath,marker,pattern,symbol')) continue;
        if (!['path','use','circle','ellipse','polygon','polyline','rect','line','text','image','foreignObject'].includes(e.localName)) continue;
        const s = getComputedStyle(e);
        if(s.display==='none' || s.visibility!=='visible' || +s.opacity===0) continue;
        const r=e.getBoundingClientRect();
        if(!r.width && !r.height) continue;
        const m=e.getScreenCTM();
        const scale=m && s.vectorEffect!=='non-scaling-stroke' ? Math.max(Math.hypot(m.a,m.b),Math.hypot(m.c,m.d)) : 1;
        const pad=1+(s.stroke==='none' ? 0 : (parseFloat(s.strokeWidth)||0)*scale/2);
        boxes.push([i,Math.floor(r.left-pad),Math.floor(r.top-pad),
                       Math.ceil(r.right+pad),Math.ceil(r.bottom+pad)]);
    }
    return boxes;
}"""
_STYLES = """() => {
    const ids = new Map([...document.querySelectorAll("*")].map((e,i)=>[e,i]));
    const found = [];
    for(const a of document.getAnimations()){
        const target = a.effect && a.effect.target;
        if(ids.has(target) && a.animationName) found.push([ids.get(target),a.animationName]);
    }
    return found;
}"""
_HIDE = """i => {
    const e = document.querySelectorAll("*")[i], old = e.getAttribute("style");
    e.style.setProperty('opacity','0','important');
    return old;
}"""
_RESTORE = """([i,old]) => {
    const e = document.querySelectorAll("*")[i];
    if(old===null) e.removeAttribute('style'); else e.setAttribute('style',old);
}"""


def png(image):
    buffer = BytesIO()
    image.save(buffer, format="PNG")
    return buffer.getvalue()


def viewport(root, width, height):
    def px(s):
        return (
            float(s.removesuffix("px"))
            if re.fullmatch(r"(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:px)?", s)
            else None
        )

    attrs = {a.name: a.value for a in root.attributes}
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
    if not (1 <= W <= 8192 and 1 <= H <= 8192 and W * H <= 16_777_216):
        raise ValueError("Output width and height must each be between 1 and 8192, with at most 16,777,216 pixels in total")
    return round(W), round(H)


class SourceMap:
    def __init__(self, vm):
        self.vm = vm
        self.nodes = []
        self.parents = []
        self.by_id = {}
        self.indices = {}
        self.targets = defaultdict(list)
        self.css = defaultdict(set)
        self.styles = {}
        stack = [(n, None) for n in reversed(vm.document.nodes)]
        while stack:
            n, parent = stack.pop()
            if not isinstance(n, Element):
                continue
            index = len(self.nodes)
            self.indices[id(n)] = index
            self.nodes.append(n)
            self.parents.append(parent)
            if n.namespace == SVG and n.local == "style":
                self.styles[index] = "".join(
                    c.value for c in n.children if getattr(c, "kind", None) in ("text", "cdata")
                )
            for a in n.attributes:
                if a.name in ("id", "xml:id"):
                    self.by_id[a.value] = index
                if (
                    n.namespace == SVG
                    and n.local in MOTION
                    and a.name in ("href", "xlink:href")
                    and a.value.startswith("#")
                ):
                    self.targets[unquote(a.value[1:])].append(index)
            stack.extend((c, index) for c in reversed(n.children))

    def where(self, name, at):
        position = self.vm.sources.position(at)
        if not self.vm.module_graph:
            position.pop("file")
        return {"name": name, **position}

    def summary(self, i):
        node = self.nodes[i]
        result = dict(index=i, **self.where(node.name, node.offset))
        result["calls"] = [self.where(*c) for c in self.vm.origins.get(id(node), ())]
        for a in node.attributes:
            if a.name in ("id", "xml:id"):
                result["id"] = a.value
        return result

    def trace(self, i):
        result = self.summary(i)
        animations = []
        css = set()
        links = set()
        current = i
        while current is not None:
            node = self.nodes[current]
            css.update(self.css[current])
            refs = References()
            refs.register(node)
            links.update(refs.pending)
            for a in node.attributes:
                if a.name in ("id", "xml:id"):
                    animations.extend(self.summary(j) for j in self.targets.get(a.value, ()))
            for child in node.children:
                if (
                    isinstance(child, Element)
                    and child.namespace == SVG
                    and child.local in MOTION
                    and not any(a.name in ("href", "xlink:href") for a in child.attributes)
                ):
                    animations.append(self.summary(self.indices[id(child)]))
            current = self.parents[current]
        result["animations"] = animations
        if css:
            result["css_animations"] = sorted(css)
            result["styles"] = [
                self.summary(j)
                for j, text in self.styles.items()
                if any(name in text for name in css)
            ]
        result["references"] = [
            self.summary(self.by_id[k]) for k in sorted(links) if k in self.by_id
        ]
        return result


def _delta(a, b):
    from PIL import ImageChops

    # Premultiply to discount hidden RGB while retaining white-on-transparent motion.
    r, g, blue, alpha = ImageChops.difference(a.convert("RGBa"), b.convert("RGBa")).split()
    return ImageChops.lighter(ImageChops.lighter(r, g), ImageChops.lighter(blue, alpha))


def _count(mask):
    return mask.histogram()[255]


def _capture(page, seconds, playheads=None):
    from PIL import Image

    actual = page.evaluate(_SEEK, seconds)
    if playheads is not None:
        playheads.append(actual)
    return Image.open(BytesIO(page.screenshot(type="png", omit_background=True))).convert("RGBA")


def _candidates(frames, mask, limit):
    """Rank by changed pixels and spatial specificity, using each pose's bounds."""
    area = mask.getbbox()
    if not area or not limit:
        return []
    hits = {}
    for boxes in frames:
        for i, x, y, r, b in boxes:
            rect = max(x, area[0]), max(y, area[1]), min(r, area[2]), min(b, area[3])
            if rect[2] <= rect[0] or rect[3] <= rect[1]:
                continue
            hits.setdefault(i, []).append((rect, max(1, (r - x) * (b - y))))
    # A coarse integral image bounds work even with many overlapping layers.
    w, h = mask.size
    grid = min(w, 160), min(h, 160)
    from PIL import Image

    weights = mask.resize(grid, resample=Image.Resampling.BOX)
    sums = [[0] * (grid[0] + 1)]
    for y in range(grid[1]):
        row = [0]
        total = 0
        for x in range(grid[0]):
            total += weights.getpixel((x, y))
            row.append(total + sums[-1][x + 1])
        sums.append(row)

    def score(box):
        (x, y, r, b), size = box
        x, y = x * grid[0] // w, y * grid[1] // h
        r, b = math.ceil(r * grid[0] / w), math.ceil(b * grid[1] / h)
        return (sums[b][r] - sums[y][r] - sums[b][x] + sums[y][x]) / math.sqrt(size)

    best = sorted(hits, key=lambda i: max(map(score, hits[i])), reverse=True)
    found = []
    for i in best[: limit * 6]:
        rects = [rect for rect, _ in hits[i]]
        count = sum(_count(mask.crop(rect)) for rect in rects)
        if len(rects) == 2:
            a, b = rects
            common = max(a[0], b[0]), max(a[1], b[1]), min(a[2], b[2]), min(a[3], b[3])
            if common[2] > common[0] and common[3] > common[1]:
                count -= _count(mask.crop(common))
        if count:
            found.append((i, count))
            if len(found) == limit:
                break
    return found


def _analyze(page, mapping, times, size, region, threshold, probe, baseline):
    from PIL import Image, ImageChops, ImageOps

    frames, boxes, playheads = [], [], []
    for t in times:
        frames.append(_capture(page, t, playheads))
        if probe:
            boxes.append(page.evaluate(_BOXES))
            if mapping.styles:
                for target, name in page.evaluate(_STYLES):
                    mapping.css[target].add(name)
    if baseline is not None:
        frames.append(baseline)
    area = Image.new("L", size)
    area.paste(255, region)
    mask = area
    diff = len(frames) == 2
    lut = [255 if i > threshold else 0 for i in range(256)]
    if diff:
        delta = ImageChops.multiply(_delta(*frames), area)
        mask = delta.point(lut)
        # Gray background retains context. Brighter red/yellow indicates larger changes.
        ramp = ImageOps.colorize(delta, "#ff3022", "#ffed75")
        base = ImageOps.grayscale(frames[0]).point(lambda i: i * 0.42).convert("RGB")
        result = Image.composite(ramp, base, mask)
    else:
        result = frames[0]
    report = {"times": times, "region": region, "width": size[0], "height": size[1], "nodes": []}
    report["actual_times"] = playheads
    if diff:
        report.update(
            threshold=threshold,
            changed_pixels=_count(mask),
            bbox=mask.getbbox(),
            max_delta=delta.getextrema()[1],
        )
    for index, overlap in _candidates(boxes, mask, probe):
        old = page.evaluate(_HIDE, index)
        try:
            hidden = [_capture(page, t) for t in times]
        finally:
            page.evaluate(_RESTORE, [index, old])
        change = _delta(frames[0], hidden[0])
        if baseline is not None:
            hidden.append(baseline)
        elif diff:
            change = ImageChops.lighter(change, _delta(frames[1], hidden[1]))
        affected = _count(ImageChops.multiply(mask, change.point(lut)))
        entry = dict(mapping.trace(index), overlap_pixels=overlap, affected_pixels=affected)
        if diff:
            remaining = _delta(*hidden).point(lut)
            entry["resolved_pixels"] = _count(ImageChops.subtract(mask, remaining))
        report["nodes"].append(entry)
    report["nodes"].sort(
        key=lambda r: (r.get("resolved_pixels", 0), r["affected_pixels"]), reverse=True
    )
    return result, report


def inspect_frames(
    vm, svg, times, *, width=None, height=None, threshold=0, region=None, probe=8, reference=None
):
    """Capture one pose, compare two poses or compare a pose to PNG bytes."""
    if vm.opaque:
        raise VelaError(0, "Rendering requires structured VELA source", "E_RENDER")
    if len(times) not in (1, 2) or any(not math.isfinite(t) or t < 0 or t > 3.4e38 for t in times):
        raise ValueError("Expected one or two finite nonnegative times in seconds")
    if reference is not None and len(times) != 1:
        raise ValueError("Specify one time when comparing against a reference image")
    if not 0 <= threshold <= 255 or not 0 <= probe <= 64:
        raise ValueError("threshold must be between 0 and 255 and probe between 0 and 64")
    mapping = SourceMap(vm)
    size = viewport(mapping.nodes[0], width, height)
    if region is None:
        if len(times) == 1 and reference is None:
            probe = 0
        region = (0, 0, *size)
    else:
        x, y, w, h = region
        if min(x, y) < 0 or min(w, h) <= 0 or x + w > size[0] or y + h > size[1]:
            raise ValueError("The region must lie inside the screenshot. Specify x y width height")
        region = (x, y, x + w, y + h)
    try:
        from PIL import Image
        from playwright.sync_api import Error, sync_playwright
    except ImportError as exc:
        raise VelaError(0, "Rendering requires vela-svg[render] and Chromium", "E_RENDER") from exc
    baseline = None
    if reference is not None:
        try:
            with Image.open(BytesIO(reference), formats=("PNG",)) as img:
                if img.size != size:
                    raise ValueError(f"The reference PNG must match the output size ({size[0]} x {size[1]})")
                baseline = img.convert("RGBA")
        except (OSError, Image.DecompressionBombError) as exc:
            raise VelaError(0, "Cannot read the reference PNG", "E_RENDER") from exc
    messages = []

    def log(line):
        if len(messages) < 20:
            messages.append(str(line)[:500])

    try:
        with sync_playwright() as runner:
            browser = runner.chromium.launch(
                executable_path=shutil.which("chromium") or shutil.which("chromium-browser"),
                args=[
                    "--disable-partial-raster",
                    "--force-color-profile=srgb",
                    "--hide-scrollbars",
                ],
            )
            try:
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
                    if route.request.url == URL and route.request.is_navigation_request():
                        route.fulfill(
                            body=svg,
                            content_type="image/svg+xml",
                            headers={"Content-Security-Policy": CSP},
                        )
                    else:
                        route.abort()

                page.route("**/*", serve)
                page.goto(URL, wait_until="load")
                names = page.evaluate(_INIT, size)
                if names != [node.name for node in mapping.nodes]:
                    raise VelaError(0, "The browser DOM differs from the compiled tree. Source lookup stopped", "E_RENDER")
                image, report = _analyze(
                    page, mapping, list(times), size, region, threshold, probe, baseline
                )
                if reference is not None:
                    report["reference_sha256"] = hashlib.sha256(reference).hexdigest()
                report.update(
                    **(vm.module_graph.manifest() if vm.module_graph else {}),
                    source_sha256=hashlib.sha256(vm.source.encode()).hexdigest(),
                    svg_sha256=hashlib.sha256(svg).hexdigest(),
                    browser=browser.version,
                    scripts=False,
                    external_resources=False,
                    seed=vm.seed,
                    browser_messages=messages,
                )
                return png(image), report
            finally:
                browser.close()
    except Error as exc:
        raise VelaError(0, f"Chromium rendering failed ({exc})", "E_RENDER") from exc
