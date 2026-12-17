"""Optional offline SVG playback and source attribution in a fresh Chromium context."""

from __future__ import annotations

import hashlib
import math
import re
import shutil
from collections import defaultdict
from contextlib import contextmanager
from io import BytesIO
from urllib.parse import unquote

from .common.errors import VelaError
from .provenance import describe, inspection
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
_BOXES = r"""([region, panels]) => {
    const all = document.querySelectorAll("*");
    const ids = new Map([...all].map((e,i)=>[e,i]));
    const boxes = new Map(), artwork = new Map(), projections = new Map(), content = [];
    const [x,y,right,bottom] = region;
    const point = right-x===1 && bottom-y===1 ? new DOMPoint(x+.5,y+.5) : null;
    // Hit testing respects clips and stacking order. Use it as a hint only:
    // artwork with pointer-events="none" can still contribute pixels.
    const layers = new Map(point ? document.elementsFromPoint(point.x,point.y).map((e,i)=>[e,all.length-i]) : []);
    const shapes = "path,use,circle,ellipse,polygon,polyline,rect,line,text,image,foreignObject";
    const defs = "defs,mask,clipPath,marker,pattern,symbol";

    function visible(e) {
        const s = getComputedStyle(e);
        return s.display!=='none' && s.visibility==='visible' && +s.opacity!==0;
    }
    function bounds(e, m, r) {
        const s = getComputedStyle(e);
        const scale=m && s.vectorEffect!=='non-scaling-stroke' ? Math.max(Math.hypot(m.a,m.b),Math.hypot(m.c,m.d)) : 1;
        const pad=1+(s.stroke==='none' ? 0 : (parseFloat(s.strokeWidth)||0)*scale/2);
        return [Math.floor(r.left-pad), Math.floor(r.top-pad),
                Math.ceil(r.right+pad), Math.ceil(r.bottom+pad)];
    }
    function projected(e, m) {
        const {x,y,width:w,height:h}=e.getBBox();
        const p=[[x,y],[x+w,y],[x,y+h],[x+w,y+h]].map(([x,y])=>new DOMPoint(x,y).matrixTransform(m));
        const xs=p.map(q=>q.x), ys=p.map(q=>q.y);
        return bounds(e,m,{left:Math.min(...xs),right:Math.max(...xs),top:Math.min(...ys),bottom:Math.max(...ys)});
    }
    function intersects([l,t,r,b]) {
        return l<right && t<bottom && x<r && y<b;
    }
    // Definitions have no client rect. Keep transforms below their original
    // parent and prepend the visible instance's CTM at the current playhead.
    function children(group) {
        if (!artwork.has(group)) {
            const parent = group.parentElement.getScreenCTM?.();
            const inverse = parent && DOMMatrix.fromMatrix(parent).inverse();
            const entries = [], container = group.closest(defs);
            if (inverse) for (const e of group.querySelectorAll(shapes)) {
                if (!(e instanceof SVGGraphicsElement) || e.closest(defs)!==container || !visible(e)) continue;
                const m=e.getScreenCTM();
                if (m) entries.push([e,inverse.multiply(m)]);
            }
            artwork.set(group,entries.reverse());
        }
        return artwork.get(group);
    }
    for(let i=0;i<all.length;i++){
        const e=all[i];
        if (!(e instanceof SVGGraphicsElement) || !e.matches(shapes) || e.closest(defs) || !visible(e)) continue;
        const r=e.getBoundingClientRect();
        if(!r.width && !r.height) continue;
        const m=e.getScreenCTM();
        const box=bounds(e,m,r);
        if(!intersects(box)) continue;
        const href=e instanceof SVGUseElement && e.href.animVal;
        // A UV face can add a private backing between the tile and the art.
        const panel=panels && href && /^#(__vela_plane_\d+_)(?:content|\d+_backed)$/.exec(href);
        const group=href && href.startsWith('#') && document.getElementById(panel?panel[1]+"content":href.slice(1));
        const rank=layers.get(e)||0;
        if(!panel || !group || !m) boxes.set(i,[...box,rank]);
        if(!(group instanceof SVGGElement) || !m) continue;
        const local=DOMMatrix.fromMatrix(m).translate(e.x.animVal.value,e.y.animVal.value);
        const clip=panel && /^url\(#(.+)\)$/.exec(e.getAttribute("clip-path"));
        const tile=clip && document.getElementById(clip[1])?.firstElementChild;
        if(tile && point && !tile.isPointInFill(point.matrixTransform(local.inverse()))) continue;
        const crop=tile ? projected(tile,local) : box;
        if(!intersects(crop)) continue;
        const matches=[];
        let covered=false;
        for(const [child,relative] of children(group)){
            const transform=local.multiply(relative);
            const [l,t,r,b]=projected(child,transform);
            const rect=[Math.max(l,crop[0]),Math.max(t,crop[1]),Math.min(r,crop[2]),Math.min(b,crop[3])];
            if(!intersects(rect) || rect[0]>=rect[2] || rect[1]>=rect[3]) continue;
            if(point && child instanceof SVGGeometryElement){
                const p=point.matrixTransform(transform.inverse());
                const s=getComputedStyle(child);
                if((s.fill==='none' || !child.isPointInFill(p)) && (s.stroke==='none' || !child.isPointInStroke(p))) continue;
            }
            const j=ids.get(child);
            if (!panel) {
                matches.push(j);
                if(matches.length===4) break;
                continue;
            }
            // Probe the source once across all its projected tiles, never sum
            // per-triangle pixel counts (tile edges intentionally overlap).
            const prev=boxes.get(j);
            boxes.set(j,prev ? [Math.min(prev[0],rect[0]),Math.min(prev[1],rect[1]),
                                Math.max(prev[2],rect[2]),Math.max(prev[3],rect[3]),Math.max(prev[4],rank)] : [...rect,rank]);
            projections.set(j,ids.get(group));
            covered=true;
        }
        if(panel && !covered) boxes.set(i,[...crop,rank]);
        if(matches.length) content.push([i,matches]);
    }
    return [[...boxes].map(([i,box])=>[i,...box]),[...projections],content];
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


def png(image):
    buffer = BytesIO()
    image.save(buffer, format="PNG")
    return buffer.getvalue()


def viewport(root, width, height):
    return viewport_size({a.name: a.value for a in root.attributes}, width, height)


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
        self.inspection = None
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

    def summary(self, i, *, brief=False):
        node = self.nodes[i]
        result = dict(index=i, **self.where(node.name, node.offset))
        result["calls"] = [self.where(*c) for c in self.vm.origins.get(id(node), ())]
        for a in node.attributes:
            if a.name in ("id", "xml:id"):
                result["id"] = a.value
        if self.inspection is None:
            self.inspection = inspection(self.vm, self.nodes)
        return describe(result, self.inspection, i, brief=brief)

    def trace(self, i, *, brief=False):
        result = self.summary(i, brief=brief)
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
                    animations.extend(self.summary(j, brief=True) for j in self.targets.get(a.value, ()))
            for child in node.children:
                if (
                    isinstance(child, Element)
                    and child.namespace == SVG
                    and child.local in MOTION
                    and not any(a.name in ("href", "xlink:href") for a in child.attributes)
                ):
                    animations.append(self.summary(self.indices[id(child)], brief=True))
            current = self.parents[current]
        result["animations"] = animations
        if css:
            result["css_animations"] = sorted(css)
            result["styles"] = [
                self.summary(j, brief=True)
                for j, text in self.styles.items()
                if any(name in text for name in css)
            ]
        result["references"] = [
            self.summary(self.by_id[k], brief=True) for k in sorted(links) if k in self.by_id
        ]
        return result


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


def _candidates(frames, mask, limit, nodes):
    """Rank by changed pixels and spatial specificity, using each pose's bounds."""
    area = mask.getbbox()
    if not area or not limit:
        return []
    hits, owners, fragments = {}, {}, defaultdict(dict)
    for boxes in frames:
        # One author primitive can produce several paths or animated pieces.
        # Hide those intersecting the query together, and merge their bounds
        # before counting coverage so overlapping fragments never double count.
        combined = {}
        for j, x, y, r, b, rank in boxes:
            drawing = nodes[j].drawing
            i = owners.setdefault(drawing, j) if drawing is not None else j
            fragments[i][j] = None
            if i in combined:
                l, t, right, bottom, old = combined[i]
                x, y, r, b, rank = min(x, l), min(y, t), max(r, right), max(b, bottom), max(rank, old)
            combined[i] = x, y, r, b, rank
        for i, (x, y, r, b, rank) in combined.items():
            rect = max(x, area[0]), max(y, area[1]), min(r, area[2]), min(b, area[3])
            if rect[2] <= rect[0] or rect[3] <= rect[1]:
                continue
            hits.setdefault(i, []).append((rect, max(1, (r - x) * (b - y)), rank))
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
        (x, y, r, b), size, rank = box
        x, y = x * grid[0] // w, y * grid[1] // h
        r, b = math.ceil(r * grid[0] / w), math.ceil(b * grid[1] / h)
        return rank, (sums[b][r] - sums[y][r] - sums[b][x] + sums[y][x]) / math.sqrt(size)

    best = sorted(hits, key=lambda i: max(map(score, hits[i])), reverse=True)
    found = []
    for i in best[: limit * 6]:
        rects = [rect for rect, _, _ in hits[i]]
        count = sum(_count(mask.crop(rect)) for rect in rects)
        if len(rects) == 2:
            a, b = rects
            common = max(a[0], b[0]), max(a[1], b[1]), min(a[2], b[2]), min(a[3], b[3])
            if common[2] > common[0] and common[3] > common[1]:
                count -= _count(mask.crop(common))
        if count:
            found.append((list(fragments[i]), count))
            if len(found) == limit:
                break
    return found


def _difference(left, right, area, lut):
    from PIL import ImageChops

    delta = ImageChops.multiply(_delta(left, right), area)
    mask = delta.point(lut)
    stats = dict(changed_pixels=_count(mask), bbox=mask.getbbox(), max_delta=delta.getextrema()[1])
    return delta, mask, stats


def _highlight(left, delta, mask):
    from PIL import Image, ImageOps

    # Gray background retains context. Brighter red/yellow indicates larger changes.
    ramp = ImageOps.colorize(delta, "#ff3022", "#ffed75")
    base = ImageOps.grayscale(left).point(lambda i: i * 0.42).convert("RGB")
    return Image.composite(ramp, base, mask)


def _mask(size, region, threshold):
    from PIL import Image

    area = Image.new("L", size)
    area.paste(255, region)
    return area, [255 if i > threshold else 0 for i in range(256)]


def _analyze(page, mapping, times, size, region, threshold, probe, baseline):
    from PIL import ImageChops

    frames, boxes, playheads = [], [], []
    projections, content = {}, defaultdict(dict)
    for t in times:
        frames.append(_capture(page, t, playheads))
        if probe:
            found, panels, groups = page.evaluate(_BOXES, [region, mapping.vm.panel_count])
            boxes.append(found)
            projections.update(panels)
            for index, matches in groups:
                content[index].update(dict.fromkeys(matches))
            if mapping.styles:
                for target, name in page.evaluate(_STYLES):
                    mapping.css[target].add(name)
    if baseline is not None:
        frames.append(baseline)
    mask, lut = _mask(size, region, threshold)
    diff = len(frames) == 2
    report = dict(times=times, actual_times=playheads, region=region, width=size[0], height=size[1], nodes=[])
    result = frames[0]
    if diff:
        delta, mask, stats = _difference(*frames, mask, lut)
        result = _highlight(frames[0], delta, mask)
        report.update(threshold=threshold, **stats)
    for indices, overlap in _candidates(boxes, mask, probe, mapping.nodes):
        index = indices[0]
        old = page.evaluate(_HIDE, indices)
        try:
            hidden = [_capture(page, t) for t in times]
        finally:
            page.evaluate(_RESTORE, old)
        change = _delta(frames[0], hidden[0])
        if baseline is not None:
            hidden.append(baseline)
        elif diff:
            change = ImageChops.lighter(change, _delta(frames[1], hidden[1]))
        affected = _count(ImageChops.multiply(mask, change.point(lut)))
        entry = dict(mapping.trace(index, brief=not affected), overlap_pixels=overlap, affected_pixels=affected)
        if len(indices) > 1:
            entry["fragments"] = len(indices)
        if index in projections:
            entry["projection"] = mapping.summary(projections[index], brief=True)
        if index in content:
            entry["content_candidates"] = [mapping.summary(j, brief=True) for j in content[index]]
        if diff:
            remaining = _delta(*hidden).point(lut)
            entry["resolved_pixels"] = _count(ImageChops.subtract(mask, remaining))
        report["nodes"].append(entry)
    report["nodes"].sort(
        key=lambda r: (r.get("resolved_pixels", 0), r["affected_pixels"]), reverse=True
    )
    return result, report


def _region(size, region):
    if region is None:
        return (0, 0, *size)
    x, y, w, h = region
    if min(x, y) < 0 or min(w, h) <= 0 or x + w > size[0] or y + h > size[1]:
        raise ValueError("The region must lie inside the screenshot. Specify x y width height")
    return (x, y, x + w, y + h)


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
def _playback(documents, size, mapping=None):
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
                pages = [_open_page(browser, svg, size, log, mapping) for svg in documents]
                yield pages, dict(browser=browser.version, scripts=False, external_resources=False,
                                  browser_messages=messages)
            finally:
                browser.close()
    except Error as exc:
        raise VelaError(0, f"Chromium rendering failed ({exc})", "E_RENDER") from exc


def _validate(times, threshold):
    if not times or any(not math.isfinite(t) or t < 0 or t > 3.4e38 for t in times):
        raise ValueError("Expected finite nonnegative times in seconds")
    if not 0 <= threshold <= 255:
        raise ValueError("threshold must be between 0 and 255")


def compare_frames(left, right, times, *, size, region=None, threshold=0, save=None):
    """Compare two SVG documents at the same times in seconds.

    Pass SVG bytes and an explicit (width, height) in pixels. An optional
    save(index, left_png, right_png, diff_png) callback receives each pair.
    """
    times = tuple(times)
    _validate(times, threshold)
    size = tuple(size)
    if len(size) != 2 or any(type(n) is not int for n in size):
        raise ValueError("Expected an integer width and height in pixels")
    _check_size(*size)
    region = _region(size, region)
    frames = []
    with _playback((left, right), size) as (pages, info):
        area, lut = _mask(size, region, threshold)
        for i, t in enumerate(times):
            actual = []
            a, b = (_screenshot(page, t, actual) for page in pages)
            image = _rgba(a)
            delta, mask, stats = _difference(image, _rgba(b), area, lut)
            frame = dict(time=t, actual_times=actual, **stats)
            if save:
                frame["files"] = save(i, a, b, png(_highlight(image, delta, mask)))
            frames.append(frame)
    changed = sum(f["changed_pixels"] > 0 for f in frames)
    return dict(samples_equal=not changed, changed_frames=changed, frames=frames, width=size[0],
                height=size[1], region=region, threshold=threshold, **info)


def inspect_frames(
    vm, svg, times, *, width=None, height=None, threshold=0, region=None, probe=8, reference=None
):
    """Capture one pose, compare two poses or compare a pose to PNG bytes."""
    if vm.opaque:
        raise VelaError(0, "Rendering requires structured VELA source", "E_RENDER")
    _validate(times, threshold)
    if len(times) not in (1, 2):
        raise ValueError("Expected one or two finite nonnegative times in seconds")
    if reference is not None and len(times) != 1:
        raise ValueError("Specify one time when comparing against a reference image")
    if not 0 <= probe <= 64:
        raise ValueError("probe must be between 0 and 64")
    mapping = SourceMap(vm)
    size = viewport(mapping.nodes[0], width, height)
    if region is None and len(times) == 1 and reference is None:
        probe = 0
    region = _region(size, region)
    baseline = None
    if reference is not None:
        try:
            from PIL import Image
        except ImportError as exc:
            raise VelaError(0, "Rendering requires vela-svg[render] and Chromium", "E_RENDER") from exc
        try:
            with Image.open(BytesIO(reference), formats=("PNG",)) as img:
                if img.size != size:
                    raise ValueError(f"The reference PNG must match the output size ({size[0]} x {size[1]})")
                baseline = img.convert("RGBA")
        except (OSError, Image.DecompressionBombError) as exc:
            raise VelaError(0, "Cannot read the reference PNG", "E_RENDER") from exc
    with _playback((svg,), size, mapping) as ([page], info):
        image, report = _analyze(page, mapping, list(times), size, region, threshold, probe, baseline)
        if reference is not None:
            report["reference_sha256"] = hashlib.sha256(reference).hexdigest()
        report.update(
            **(vm.module_graph.manifest() if vm.module_graph else {}),
            source_sha256=hashlib.sha256(vm.source.encode()).hexdigest(),
            svg_sha256=hashlib.sha256(svg).hexdigest(),
            seed=vm.seed,
            **info,
        )
        return png(image), report
