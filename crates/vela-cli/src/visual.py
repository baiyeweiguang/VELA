# Appended to _browser.py in the native CLI. No installed VELA package required.
import base64
import json
import sys
import xml.etree.ElementTree as ET
from bisect import bisect_right
from collections import Counter, defaultdict
from pathlib import Path

# Collect evidence, not layout policy. Limit pairwise comparisons to rendered
# text. For other artwork an intentional bleed or overlap is commonplace.
_OBSERVE = r"""() => {
    const all = [...document.querySelectorAll("*")];
    const ids = new Map(all.map((e,i)=>[e,i]));
    const root = document.documentElement;
    const {width:w,height:h}=root.getBoundingClientRect();
    const labels=[], objects=[], risks=[];
    let truncated=false;
    for(const e of document.querySelectorAll("text,[id]")){
        if(!(e instanceof SVGGraphicsElement) || e===root ||
            e.closest("defs,clipPath,mask,pattern,marker,symbol,filter"))continue;
        if(objects.length>=512){truncated=true;break;}
        const r=e.getBoundingClientRect(), s=getComputedStyle(e);
        const box=[Math.floor(r.left),Math.floor(r.top),Math.ceil(r.right),Math.ceil(r.bottom)];
        const obj={index:ids.get(e),name:e.nodeName,id:e.id.slice(0,100),box};
        let hidden=s.visibility!=="visible"||r.width*r.height===0;
        for(let n=e;n && !hidden;n=n.parentElement){
            const style=getComputedStyle(n);
            hidden=style.display==="none" || Number(style.opacity)===0;
        }
        const outside=r.right<=0||r.bottom<=0||r.left>=w||r.top>=h;
        obj.state=hidden?"hidden":outside?"offscreen":"present";
        objects.push(obj);
        if(hidden || e.localName!=="text" || !e.textContent.trim())continue;
        if(r.left < -1 || r.right>w+1 || r.top < -1 || r.bottom > h+1)
            risks.push({kind:"text-overflow",object:obj,box,score:70});
        if(outside)continue;
        const el={obj,r};
        for(const x of labels){
            const a=x.r;
            const area=(Math.min(r.right,a.right)-Math.max(r.left,a.left))
                      *Math.max(0,Math.min(r.bottom,a.bottom)-Math.max(r.top,a.top));
            if(area>.25*Math.min(r.width*r.height,a.width*a.height))
                risks.push({kind:"text-overlap",object:obj,other:x.obj,box,score:60});
        }
        labels.push(el);
        // Hit tests only nominate possible covering layers. A subsequent
        // hide-and-repaint checks the label's actual pixel contribution.
        if(labels.length<=64){
            const hits=document.elementsFromPoint(r.x+r.width/2,r.y+r.height/2);
            const above=hits[0];
            if(above && above!==root && !e.contains(above) && !above.contains(e) && ids.has(above))
                risks.push({kind:"covered-text",object:obj,box,score:80,
                    other:{index:ids.get(above),id:above.id.slice(0,100),name:above.nodeName}});
        }
        if(risks.length>=64){truncated=true;break;}
    }
    return {risks,objects,truncated};
}"""

_ATTRIBUTION = """([x,y,w,h]) => {
    const all=[...document.querySelectorAll("*")];
    const target=document.elementsFromPoint((x+w)/2,(y+h)/2)
        .find(e=>e instanceof SVGGraphicsElement && e!==document.documentElement &&
            getComputedStyle(e).mixBlendMode==="normal" && getComputedStyle(e).filter==="none");
    if(target)return {index:all.indexOf(target),name:target.nodeName,id:target.id.slice(0,100)};
}"""


def seconds(raw):
    m = re.fullmatch(r"(-?\d+(?:\.\d*)?|\.\d+)(ms|s)?", raw.strip())
    if m:
        t = float(m[1]) / (1000 if m[2] == "ms" else 1)
        if math.isfinite(t):
            return t


def spread_phases(times, end, periods, events):
    """Fill the remaining seeks by splitting gaps in time and in each cycle."""
    # Bound the work even for thousands of unrelated clocks or keyframes.
    knots = sorted(t for t in events if 0 <= t <= end)
    candidates = set(knots[::max(1, math.ceil(len(knots)/512))])
    candidates.update(end*i/128 for i in range(1, 128))
    for d in periods:
        # A uniform grid alone can alias a fast cycle, e.g. 128 revolutions.
        for i in range(16):
            t = end*(i+.5)/16
            candidates.add(t - t % d + d*i/16)
    while len(times) < 16:
        clocks = []
        for d in [end, *periods]:
            phases = sorted((t % d)/d for t in times)
            clocks.append((d, phases + [1.]))

        def score(t):
            # Splitting a gap of size a+b reduces the sum of squared gaps
            # by 2ab. Use normalized phases so fast clocks also get a vote.
            gain = 0.
            for d, phases in clocks:
                u = (t % d)/d
                i = bisect_right(phases, u, hi=len(phases)-1)
                gain += (u-phases[i-1])*(phases[i]-u)
            return gain, t in events, t

        choices = (t for t in candidates if 0 < t < end and all(abs(t-u) >= 1e-6 for u in times))
        best = max(choices, key=score, default=None)
        if best is None:
            break
        times.add(best)


def schedule(root, css):
    """Reserve budget for resets, short events and distinct motion phases."""
    periods, events, windows = set(), set(), set()
    repeating = Counter()
    end = total = skipped = 0
    loop = True
    for e in root.iter():
        if e.tag.rsplit("}", 1)[-1] not in ("animate", "animateTransform", "animateMotion", "set"):
            continue
        total += 1
        if total > 65536:
            skipped += 1
            loop = False
            continue
        start = seconds(e.get("begin", "0"))
        d = seconds(e.get("dur", ""))
        if start is None or not d or d < 0 or d > 3600 or abs(start) > 3600:
            skipped += 1
            loop = False
            continue
        repeated=e.get("repeatCount")=="indefinite"
        if start < 0 and repeated:
            start = start % d - d if start % d else 0.
        end = max(end, d if repeated and start<=0 else start+d)
        periods.add(d)
        if repeated and start <= 0:
            repeating[d] += 1
        loop &= start <= 0 and repeated
        events.update([max(0,start), max(0,start+d)])
        if start > 0:
            windows.add((min(.001, start, d/2), start, False))
        raw = e.get("keyTimes")
        values = e.get("values", "").rstrip(";")
        n = min(2049, values.count(";")+1)
        try:
            knots = ([float(k) for k in raw.split(";", 2049)[:2049]] if raw
                     else [i/(n-1) for i in range(n)] if n > 1 else [0, 1])
        except ValueError:
            skipped += 1
            continue
        times = [start+u*d for u in knots if 0 <= u <= 1]
        if start<0 and repeated:
            times += [t+d for t in times[1:] if t<=0]
        times = [round(t, 8) for t in times if t>=0]
        if len(events) > 65536 or len(windows)>65536:
            skipped += 1
            continue
        events.update(times)
        # Preserve an isolated out-and-back frame even on a uniform clock.
        # Don't duplicate large animated path tables just to compare strings.
        rows = values.split(";") if start >= 0 and len(values) <= 65536 and n == len(times) else []
        for i, (a, b, c) in enumerate(zip(times, times[1:], times[2:])):
            # A short excursion needs the peak and both neighboring frames.
            # Uniform resampling of a long track is not a series of flashes.
            peak = (rows and rows[i] != rows[i+1] and rows[i] == rows[i+2]
                    and (i == 0 or rows[i-1] == rows[i])
                    and (i+3 == len(times) or rows[i+3] == rows[i]))
            dense = not peak and len(knots) > 4 and max(b-a, c-b) >= .99*d/(len(knots)-1)
            windows.add((min(b-a, c-b), b, dense))
        if e.get("calcMode") == "discrete" or e.tag.endswith("set"):
            for switch in times[1:-1]:
                windows.add((min(.001,switch,d/2),switch,False))
            for a, b in zip(times, times[1:]):
                windows.add(((b-a)/2, (a+b)/2, False))
    for first, d, infinite in css:
        if d and 0 < d <= 3600:
            end = max(end, first+d)
            events.update([max(0, first), first+d])
            if infinite and first <= 0:
                repeating[d] += 1
    end = min(end, 3600)
    loop = loop and bool(periods) and not css and all(abs(end/d-round(end/d)) < 1e-8 for d in periods)
    times = {0.0}
    triples = []
    if end:
        clocks = sorted((d for d in repeating if 1e-6 <= d < end),
                        key=lambda d: (-repeating[d], d))[:12]
        times.add(end)
        if not clocks:
            times.update([end/2, end/4, 3*end/4])
        if loop:
            epsilon = min(.001, end/10)
            times.update([end-epsilon*2, end-epsilon, epsilon])
        # Prefer isolated switches, then spread seeks across the work. An
        # ordinary dense linear sequence is already covered by layout samples.
        for gap, t, dense in sorted(windows, key=lambda w: (w[2], round(w[0],6), w[1])):
            if clocks and dense:
                continue
            if gap < 1e-6 or gap > .06 or t+gap > end or t-gap < -1e-8:
                continue
            group = (round(t-gap, 8), t, round(t+gap, 8))
            group = tuple(next((v for v in times if abs(v-u)<1e-6),u) for u in group)
            if len(times.union(group)) <= 16:
                times.update(group)
                triples.append(group)
            if len(times) >= 15 or len(triples) >= (2 if clocks else 4):
                break
        if clocks:
            spread_phases(times, end, clocks, events)
        candidates = {t for t in events if 0<=t<=end}
        while candidates and len(times)<16:
            gap,t = max((min(abs(t-u) for u in times),t) for t in candidates)
            if gap<1e-6:
                break
            times.add(t)
            candidates.remove(t)
    return sorted(times), triples, dict(duration=end, loop=loop, animations=total,
                                      css_animations=len(css), skipped_animations=skipped,
                                      candidate_times=len(events))


def difference_stats(delta):
    # 8-bit maximum absolute premultiplied RGBA channel difference per pixel.
    hist = delta.histogram()
    total = sum(hist)
    return dict(comparison_size=delta.size, changed_pixels=total-hist[0],
                max_delta=delta.getextrema()[1], mean_delta=round(sum(i*n for i,n in enumerate(hist))/total, 6),
                box=delta.getbbox())


# Replay all anchors for a common interval together. This is a DOM readback,
# independent of the certified bounds. It never takes a screenshot.
_REPLAY = """({checks,start,end,closed,n}) => {
    const seek = """ + _SEEK + """;
    const root = document.documentElement;
    const pairs = checks.map(check => ({
        px:check.px, row:{samples:0},
        points:check.points.map(([id,x,y])=>[document.getElementById(id),new DOMPoint(x,y)])
    }));
    for(let i=0;i<n;i++){
        const t = n===1 ? start : i===n-1 ? (closed ? end : end-Math.min((end-start)/(n-1)/2,Math.max(2e-6,end*2e-7)))
                          : start+(end-start)*i/(n-1);
        const actual = seek(t);
        if(actual<start || actual>end || (!closed && actual===end)) continue;
        const inverse = root.getScreenCTM()?.inverse();
        if(!inverse) continue;
        for(const {px,points,row} of pairs){
            const [a,b] = points.map(([el,p])=>{
                const m = el?.getScreenCTM?.();
                return m && p.matrixTransform(px ? m : inverse.multiply(m));
            });
            if(!a || !b)continue;
            const value = Math.hypot(a.x-b.x,a.y-b.y);
            if(!Number.isFinite(value))continue;
            if(!row.samples || value>row.max){row.max=value; row.max_time=actual;}
            if(!row.samples || value<row.min){row.min=value; row.min_time=actual;}
            row.samples++;
        }
    }
    return pairs.map(p=>p.row);
}"""


def replay_anchors(page, checks, add, size, animations):
    from fractions import Fraction

    groups = defaultdict(list)
    rows = []
    allowance = .001

    def number(s):
        v = float(Fraction(s))
        if not math.isfinite(v):
            raise ValueError("Out of range")
        return v

    for check in checks[:32]:
        try:
            start, end = number(check["start"]), number(check["end"])
            if not 0 <= start < end <= 3600:
                continue
            points = [[p["id"], *map(number,p["xy"])] for p in check["anchors"]]
            bounds = [number(check["bounds"][k]) for k in ("lo","hi")]
        except (ValueError, OverflowError):
            continue
        groups[start,end,check["end_inclusive"]].append((
            check, bounds, dict(points=points, px=check["unit"]=="CSS px")))
    # Seeking a large document updates every active animation. Bound that
    # work as well as the number of probes, and read static scenes only once.
    budget = min(961, 100_000 // max(1, animations))
    seeks = 0
    for (start,end,closed), group in groups.items():
        n = max(2, min(budget//len(groups), math.ceil((end-start)*120)+1)) if animations else 1
        data = page.evaluate(_REPLAY, dict(checks=[v for _,_,v in group], start=start,
                                           end=end, closed=closed, n=n))
        seeks += n
        for (check,(lo,hi),_), row in zip(group,data):
            if not row["samples"]:
                continue
            row.update(claim=check["claim_index"], condition=check["condition"], requested=n,
                       objects=[p["id"] for p in check["anchors"]], unit=check["unit"])
            rows.append(row)
            # Allow 0.001 unit for browser rounding. No such allowance
            # applies to the verifier itself.
            low = lo-row["min"]
            high = row["max"]-hi
            row["excess"] = max(0.,low,high)
            if row["excess"] > allowance:
                t = row["min_time" if low>high else "max_time"]
                add(dict(kind="anchor-drift", score=95, box=[0,0,*size], bounds=[lo,hi],
                         measured=row["min" if low>high else "max"], **row), t)
    return dict(evidence="sampled", seeks=seeks, checks=rows, skipped=len(checks)-len(rows),
                allowance=allowance)


# Sparse poses can show A -> B -> A for a smooth motion or a tiled layer
# resetting. Locate the sharpest change on *each* side before scoring it.
_BRACKET = """([index,left,right,threshold]) => {
    const seek = """ + _SEEK + """;
    const el = document.querySelectorAll("*")[index];
    function at(t){
        const time=seek(t), r=el.getBoundingClientRect();
        return {time,t,box:[Math.floor(r.left),Math.floor(r.top),Math.ceil(r.right),Math.ceil(r.bottom)],
                x:r.left+r.width/2,y:r.top+r.height/2};
    }
    function gap(a,b){return Math.hypot(a.x-b.x,a.y-b.y);}
    let a=at(left), b=at(right), probes=2;
    while(b.t-a.t>.001 && probes<24 && gap(a,b)>threshold){
        const mid=at((a.t+b.t)/2);
        probes++;
        if(gap(a,mid)>gap(mid,b)) b=mid;
        else a=mid;
    }
    return {a,b,gap:gap(a,b),probes};
}"""


def jump_candidates(records, size, seam):
    def jump(p, q):
        return math.hypot(*(sum(p["box"][i::2])/2-sum(q["box"][i::2])/2 for i in (0,1)))

    seen = set()
    for (ta,_,a),(tb,t,b),(tc,_,c) in zip(records,records[1:],records[2:]):
        if a["state"] == b["state"] == c["state"] == "present":
            if min(jump(a,b),jump(b,c)) > .25*max(size) and jump(a,c) < .025*max(size):
                edges = [(ta,tb),(tb,tc)]
                seen.update(edges)
                yield t,b,edges
    # A discrete excursion may occupy several consecutive samples.
    for (ta,_,a),(tb,t,b) in zip(records,records[1:]):
        if (tb!=seam and tb-ta <= 1/60 and (ta,tb) not in seen and a["state"] == b["state"] == "present"
                and jump(a,b) > .25*max(size)):
            yield t,b,[(ta,tb)]


def inspect_jump(page, index, start, end, size, budget, crop):
    from PIL import Image, ImageChops, ImageFilter

    threshold = .025*max(size)
    edge = page.evaluate(_BRACKET, [index,start,end,threshold])
    a,b = edge["a"], edge["b"]
    result = dict(times=[a["time"],b["time"]], probes=edge["probes"],
                  displacement=round(edge["gap"],4), screenshots=0, status="unresolved")
    if edge["gap"] <= threshold:
        result["status"] = "gradual"
        return result
    gap = b["t"]-a["t"]
    if not budget or a["time"] >= b["time"] or gap > .001:
        return result
    # Restrict comparison to the moving layer, including both positions.
    x,y,r,d = [f(i,j) for f,i,j in zip((min,min,max,max),a["box"],b["box"])]
    box = [max(0,x-2), max(0,y-2), min(size[0],r+2), min(size[1],d+2)]
    if box[0]>=box[2] or box[1]>=box[3]:
        return result
    actual = []
    frames = [_capture(page,t,actual).crop(box)
              for t in (max(0,a["t"]-gap), a["t"], b["t"], b["t"]+gap)]
    before,delta,after = [_delta(i,j) for i,j in zip(frames,frames[1:])]
    excess = ImageChops.subtract(delta,ImageChops.lighter(before,after))
    # Antialiasing can affect a narrow edge on each seek. A visible reset
    # leaves a coherent patch after discounting adjacent motion.
    patch = excess.point(lambda p: 255 if p>=48 else 0).filter(ImageFilter.MinFilter(3))
    pixels = _count(patch)
    # Preserve small high-contrast features such as a one-pixel pointer.
    strong = sum(excess.histogram()[160:])
    result.update(status="visible" if pixels>=4 or strong>=8 else "no-visible-jump", box=box,
                  screenshots=4, times=actual, excess=difference_stats(excess),
                  changed_pixels=max(pixels,strong), mean_deltas=[difference_stats(v)["mean_delta"]
                                                      for v in (before,delta,after)])
    if crop and result["status"] == "visible":
        for frame in frames[1:3]:
            frame.thumbnail((180,160))
        w,h = frames[1].size
        pair = Image.new("RGBA",(2*w+2,h))
        pair.paste(frames[1],(0,0))
        pair.paste(frames[2],(w+2,0))
        out = BytesIO()
        pair.save(out,format="PNG")
        result["crop_png"] = base64.b64encode(out.getvalue()).decode("ascii")
    return result


def inspect(svg, crops):
    from PIL import Image, ImageChops, ImageFilter
    # Only compiler-emitted XML is accepted. Avoid resolving custom entities.
    if b"<!DOCTYPE" in svg:
        raise ValueError("Visual inspection requires an SVG without a DTD")
    root = ET.fromstring(svg)
    w, h = size = viewport_size(root.attrib, None, None)
    request = json.loads(Path("request.json").read_bytes())
    findings = {}
    states = defaultdict(list)
    playheads = []
    hidden_probes = 0
    probed = set()
    truncated = False

    def add(item, t):
        key = (item["kind"], item.get("object", {}).get("index"), item.get("other", {}).get("index"),
               item.get("claim"), item.get("condition"))
        if key in findings:
            findings[key]["observations"] += 1
            return
        findings[key] = dict(item, time=t, observations=1)

    with playback([svg], size) as ([page], info):
        matched = request["names"] == page.evaluate('() => [...document.querySelectorAll("*")].map(e=>e.nodeName)')
        css = page.evaluate("""() => document.getAnimations().map(a=>{
            const t=a.effect.getComputedTiming();return [t.delay/1000,t.duration/1000,t.iterations===Infinity]})""")
        times, triples, coverage = schedule(root, css)
        # Full-resolution layout and text probes. Keep a bounded, downscaled
        # copy for temporal comparisons, including alpha on transparent works.
        frames = {}
        scale = min(1., 960 / max(w, h))
        small = (max(1, round(scale*w)), max(1, round(scale*h)))
        for t in times:
            frame = _capture(page, t, playheads)
            frames[t] = frame.resize(small) if small != size else frame
            scan = page.evaluate(_OBSERVE)
            truncated |= scan["truncated"]
            for obj in scan["objects"]:
                states[obj["index"]].append((t,playheads[-1],obj))
            for item in scan["risks"]:
                if item["kind"] == "covered-text":
                    pair = (item["object"]["index"],item["other"]["index"])
                    if pair in probed:
                        continue
                    probed.add(pair)
                    if hidden_probes >= 3:
                        truncated = True
                        continue
                    old = page.evaluate(_HIDE, [item["object"]["index"]])
                    try:
                        other = _capture(page, t)
                        hidden_probes += 1
                    finally:
                        page.evaluate(_RESTORE, old)
                    if _delta(other, frame).getextrema()[1] > 3:
                        continue
                    item["evidence"] = "No material change after hiding text. Covering layer is a hit-test candidate."
                add(item, playheads[-1])
        if not any(frame.getbbox() for frame in frames.values()):
            add(dict(kind="blank-viewport", box=[0,0,w,h], score=75), playheads[0])
        if request["checks"]:
            replay = replay_anchors(page,request["checks"],add,size,coverage["animations"]+len(css))
            coverage["anchor_replay"] = replay
            truncated |= replay["skipped"] > 0 or any(r["samples"] < r["requested"] for r in replay["checks"])
        jump_checks = []
        jump_captures = 0
        # Aligned loop resets already get a dedicated composite comparison.
        seam_time = coverage["duration"] if coverage["loop"] else None
        for records in states.values():
            for (_,_,a), (_,t,b), (_,_,c) in zip(records, records[1:], records[2:]):
                if a["state"] == c["state"] == "present" and b["state"] != "present":
                    add(dict(kind="disappearance", object=b, box=a["box"], score=90), t)
            for t,b,edges in jump_candidates(records,size,seam_time):
                item = dict(kind="position-jump", object=b, box=b["box"], score=65)
                if len(jump_checks) >= 4:
                    truncated = True
                    add(item,t)
                    continue
                check = dict(id=b["id"], time=t, edges=[], evidence="sampled")
                jump_checks.append(check)
                for start,end in edges:
                    edge = inspect_jump(page,b["index"],start,end,size,jump_captures<16,crops)
                    jump_captures += edge["screenshots"]
                    check["edges"].append(edge)
                    if edge["status"] == "unresolved":
                        truncated = True
                        add(item,t)
                        break
                    if edge["status"] == "visible":
                        item.update(box=edge["box"], changed_pixels=edge["changed_pixels"],
                                    evidence="sampled local change above adjacent motion")
                        if "crop_png" in edge:
                            item.update(crop_png=edge.pop("crop_png"), crop_box=edge["box"],
                                        crop_times=edge["times"][1:3])
                        add(item,edge["times"][2])
                        break
        if jump_checks:
            coverage["jump_checks"] = jump_checks

        def temporal(kind, t, delta, reference):
            # Local change well above adjacent motion. Report a candidate only.
            if kind == "flash":
                # The two exterior frames must agree in a surrounding patch.
                # Fast panning can put identical background under a moving dot
                # at both exterior times but still move its nearby neighbors.
                tiles = tuple(max(1, v//8) for v in small)
                nearby = reference.resize(tiles, Image.Resampling.BOX).filter(ImageFilter.MaxFilter(7))
                motion = nearby.point(lambda v: 255 if v >= 28 else 0)
                reference = ImageChops.lighter(reference, motion.resize(small, Image.Resampling.NEAREST))
            mask = ImageChops.subtract(delta, reference).point(lambda p: 255 if p >= 60 else 0)
            # A moving edge briefly changes individual pixels. Require a
            # coherent patch to change together and return on the next seek.
            mask = mask.filter(ImageFilter.MinFilter(5))
            # Disconnected moving speckles can add up to a large global
            # count. Keep evidence only near a locally dense changed patch.
            density = mask.filter(ImageFilter.BoxBlur(6))
            centers = density.point(lambda p: 255 if p >= 96 else 0)
            if not centers.getbbox():
                return
            mask = ImageChops.multiply(mask, centers.filter(ImageFilter.MaxFilter(5)))
            count = _count(mask)
            if count < 12:
                return
            box = [round(v*size[i%2]/small[i%2]) for i,v in enumerate(mask.getbbox())]
            actual = page.evaluate(_SEEK, t)
            for risk in findings.values():
                if risk["kind"]=="disappearance" and abs(actual-risk["time"])<1e-5:
                    x,y,r,b=risk["box"]
                    if box[0]>=x-2 and box[1]>=y-2 and box[2]<=r+2 and box[3]<=b+2:
                        risk.update(changed_pixels=count, comparison_size=small)
                        return
            item = dict(kind=kind, box=box, score=85, changed_pixels=count, comparison_size=small)
            target = page.evaluate(_ATTRIBUTION, box)
            if target:
                item.update(object=target, attribution="hit-test candidate")
            add(item, actual)

        for a,b,c in triples:
            if c-a <= .12:
                temporal("flash", b, ImageChops.darker(_delta(frames[a],frames[b]),_delta(frames[b],frames[c])),
                         _delta(frames[a],frames[c]))
        if coverage["loop"]:
            d = coverage["duration"]
            step = min(.001,d/10)
            seam = _delta(frames[d-step], frames[0])
            normal = ImageChops.lighter(_delta(frames[d-step*2],frames[d-step]), _delta(frames[0],frames[step]))
            coverage["seam_sample"] = [playheads[times.index(d-step)], playheads[0]]
            coverage["seam"] = dict(
                evidence="sampled", times=coverage["seam_sample"], **difference_stats(seam),
                excess=difference_stats(ImageChops.subtract(seam, normal)),
                reset=dict(times=[playheads[times.index(d)], playheads[0]],
                           **difference_stats(_delta(frames[d], frames[0]))))
            temporal("loop-jump", d-step, seam, normal)

        if info["browser_messages"]:
            add(dict(kind="browser-error",box=[0,0,w,h],score=50),0)
        risks = sorted(findings.values(), key=lambda item: -item["score"])[:3]
        for item in risks:
            del item["score"]
            if crops and "crop_png" not in item:
                x,y,r,b = item["box"]
                box = (max(0,x-12),max(0,y-12),min(w,r+12),min(h,b+12))
                if box[0]<box[2] and box[1]<box[3]:
                    crop = _capture(page, item["time"]).crop(box)
                    crop.thumbnail((240,160))
                    out = BytesIO()
                    crop.save(out,format="PNG")
                    item.update(crop_png=base64.b64encode(out.getvalue()).decode("ascii"),crop_box=box)
        recaptures = sum("crop_png" in i and "crop_times" not in i for i in risks)
        coverage.update(screenshots=len(times)+hidden_probes+jump_captures+recaptures,
                        sampled_only=True, time_limit=3600, sample_limit=16)
        return dict(status="risk" if risks else "sampled", evidence="sampled", risks=risks,
                    risk_count=len(findings), viewport=size, times=playheads, requested_times=times,
                    coverage=coverage, source_map=matched, truncated=truncated, hide_probes=hidden_probes,
                    browser_starts=1, **info)


def seek_time(raw):
    from fractions import Fraction

    raw = str(raw)
    t = float(Fraction(raw.rstrip("⁻")))
    if raw.endswith("⁻"):
        # SMIL seek takes a float. Leave a representable gap before the reset.
        return max(0., t - max(.000001, t * 1e-6))
    return t


def diagnostic_pose(report):
    from fractions import Fraction

    witness = report.get("witness", {})
    diag = report.get("diagnostic", {})
    objects = witness.get("objects") or diag.get("objects") or []
    time = witness.get("t")
    comparison = witness.get("comparison") or diag.get("comparison", {})
    if time is None:
        time = comparison.get("time")
    if not objects:
        objects = comparison.get("objects") or ([comparison["object"]] if "object" in comparison else [])
    if time is not None:
        return float(Fraction(str(time))), objects, "witness"
    if "sample" in diag:
        return float(Fraction(diag["sample"]["time"])), objects, "sample"
    if "interval" in diag:
        span = diag["interval"]
        return float((Fraction(span["lo"]) + Fraction(span["hi"])) / 2), objects, "interval midpoint"
    if comparison.get("times"):
        return seek_time(comparison["times"][-1]), objects, "seam sample"
    if report.get("state_checks"):
        state = report["state_checks"][-1]
        return seek_time(state["times"][-1]), [state["object"]], "seam sample"
    if not objects:
        raise ValueError("No SVG time or objects in this diagnostic")
    return 0.0, objects, "context only"



def evidence(svg):
    from PIL import ImageDraw

    report = json.loads(Path("request.json").read_bytes())
    t, objects, selection = diagnostic_pose(report)
    if not math.isfinite(t) or not 0 <= t <= 3.4028234e38 or b"<!DOCTYPE" in svg:
        raise ValueError("Unsupported SVG diagnostic")
    w, h = size = viewport_size(ET.fromstring(svg).attrib, None, None)
    actual = []
    with playback([svg], size) as ([page], info):
        comparison = (report.get("witness") or report.get("diagnostic", {})).get("comparison", {})
        if comparison.get("attribute") == "composite" and comparison.get("times"):
            requested = list(map(seek_time, comparison["times"]))
            if any(not math.isfinite(u) or not 0 <= u <= 3.4028234e38 for u in requested):
                raise ValueError("Unsupported frame comparison time")
            a, b = (_capture(page, u, actual) for u in requested)
            return dict(status="sampled", evidence="sampled", claim_status=report["status"],
                        selection="composite", requested_times=requested, times=actual, viewport=size,
                        difference=difference_stats(_delta(a, b)), browser_starts=1, **info)
        image = _capture(page, t, actual)
        boxes = page.evaluate("""ids => ids.map(id => {
            const el = document.getElementById(id);
            if (!el) return null;
            const r = el.getBoundingClientRect();
            return [r.left, r.top, r.right, r.bottom];
        })""", objects)
        draw = ImageDraw.Draw(image)
        region = [w, h, 0, 0]
        for i, box in enumerate(boxes):
            if not box:
                continue
            x, y, r, b = [max(-4, min(v, max(w, h)+4)) for v in box]
            if x > w or y > h or r < 0 or b < 0:
                continue
            region = [min(region[0],x), min(region[1],y), max(region[2],r), max(region[3],b)]
            draw.rectangle((x-2,y-2,r+2,b+2), outline="#ed295b" if i%2 == 0 else "#009aff", width=2)
        x, y, r, b = region
        crop = [max(0,int(x)-16),max(0,int(y)-16),min(w,int(r)+17),min(h,int(b)+17)]
        data = dict(status="sampled", evidence="sampled", claim_status=report["status"],
                    selection=selection, requested_times=[t], times=actual, viewport=size,
                    objects=objects, boxes=boxes, browser_starts=1, **info)
        if x <= r and y <= b:
            tile = image.crop(crop)
            tile.thumbnail((384,256))
            out = BytesIO()
            tile.save(out, format="PNG")
            data.update(crop_box=crop,crop_png=base64.b64encode(out.getvalue()).decode("ascii"))
        return data


try:
    svg = Path("scene.svg").read_bytes()
    report = evidence(svg) if sys.argv[1] == "evidence" else inspect(svg, sys.argv[1] == "crops")
    print(json.dumps(report, allow_nan=False))
except ImportError:
    sys.exit("Install vela-svg[render] and Chromium for visual inspection")
except Exception as exc:
    sys.exit(str(exc))
