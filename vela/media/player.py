"""Offline HTML player. Only its fixed script is allowed to execute."""

from __future__ import annotations

import hashlib
import json
import re
from base64 import b64encode
from xml.etree import ElementTree

from ..common.errors import VelaError
from ..preview import MOTION, viewport
from ..svg.checks import clock_seconds
from ..svg.model import SVG, Attribute, Element

# Controlled playback can seek clock offsets and SMIL syncbases, not user events.
_SYNC = re.compile(r"[\w.:-]+\.(?:begin|end|repeat\(\d+\))\s*([+-].*)?")
_CSS = re.compile(r"""@import\b|image-set\s*\(|url\(\s*['"]?([^'"\s)]+)""", re.IGNORECASE)


def _unsupported(feature):
    raise VelaError(0, f"The HTML player does not support {feature}. Export the original assets instead", "E_EXPORT_UNSUPPORTED")


def _seekable(time):
    sync = _SYNC.fullmatch(time)
    offset = (sync[1] or "0") if sync else time
    return clock_seconds(offset, signed=True) is not None


def _style(text):
    # Capability diagnostics. Actual isolation is enforced by CSP and sandbox.
    if "\\" in text or re.search(r":(?:active|hover|focus|target)\b", text, re.IGNORECASE):
        _unsupported("interactive styles or escaped CSS")
    for match in _CSS.finditer(text):
        if not (match[1] or "").startswith(("#", "data:image/", "data:font/")):
            _unsupported("external CSS resources")


def validate_svg(data, opaque):
    if opaque or b"<!DOCTYPE" in data or b"<?xml-stylesheet" in data:
        _unsupported("unstructured SVG or external stylesheets")
    try:
        root = ElementTree.fromstring(data)
    except ElementTree.ParseError:
        _unsupported("invalid SVG")
    if root.tag != f"{{{SVG}}}svg":
        _unsupported("a non-SVG root element")
    for node in root.iter():
        if not node.tag.startswith(f"{{{SVG}}}"):
            _unsupported("elements from other namespaces")
        tag = node.tag.rsplit("}", 1)[-1]
        if tag.lower() in ("script", "foreignobject", "iframe", "audio", "video", "a"):
            _unsupported(f"the {tag} element")
        if tag == "style":
            _style("".join(node.itertext()))
        for attr, value in node.attrib.items():
            name = attr.rsplit("}", 1)[-1].lower()
            if name.startswith("on") or name == "base":
                _unsupported(f"the {name} attribute")
            if name in ("src", "href"):
                if value.startswith("#") or (tag in ("image", "feImage") and value.startswith("data:image/")):
                    continue
                _unsupported("external resources")
            if name == "attributename":
                target = value.split(":")[-1].strip().lower()
                if target.startswith("on") or target in ("href", "src", "base", "style"):
                    _unsupported(f"animation of {value}")
            if (name in ("begin", "end") and (tag in MOTION or tag == "animateColor")
                    and any(not _seekable(t.strip()) for t in value.split(";"))):
                _unsupported("event-driven animation")
            if name == "style" or "url(" in value.lower():
                _style(value)
    try:
        attrs = [Attribute(k, v, 0) for k, v in root.attrib.items()]
        return viewport(Element("svg", SVG, attrs, 0), None, None)
    except ValueError as exc:
        raise VelaError(0, f"Cannot determine player dimensions ({exc})", "E_EXPORT_UNSUPPORTED") from exc


# Only numeric settings enter the shell. Keep both SVG and audio base64 encoded
# outside the executable script, including when the SVG contains HTML end tags.
_SHELL = """<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'sha256-@hash@'; style-src 'unsafe-inline'; img-src data:; font-src data:; base-uri 'none'; form-action 'none'">
<title>VELA</title>
<style>
*{box-sizing:border-box}
body{margin:0;background:#111621;color:#f7f9ff;font:15px/1.5 system-ui,sans-serif;
  display:flex;flex-direction:column;height:100vh;height:100dvh}
main{position:relative;min-height:0;flex:1;overflow:hidden}
iframe{position:absolute;left:50%;top:50%;border:0;background:white;pointer-events:none}
footer{padding:12px clamp(14px,3vw,32px);display:flex;gap:12px;align-items:center;flex-wrap:wrap}
[hidden]{display:none}
button{font:inherit;cursor:pointer;border:0;border-radius:6px;color:inherit;
  background:#293446;padding:6px 14px}
#play,[aria-pressed=true]{color:#112436;background:#86ddcc}
button:hover{filter:brightness(1.15)}
input{margin:0;accent-color:#86ddcc;cursor:pointer}
#seek{width:100%}
#volume{width:96px}
output{font-variant-numeric:tabular-nums;margin-right:auto;font-size:14px}
@media(max-width:600px){footer{gap:8px}button{padding:6px 10px}output{font-size:12px}}
</style>
<main><iframe title="VELA animation" sandbox="allow-same-origin" tabindex="-1" inert></iframe></main>
<footer hidden>
  <input id="seek" type="range" aria-label="Time" min="0" step="any" value="0">
  <button id="play">Play</button>
  <output id="time"></output>
  <button id="replay">Replay</button>
  <button id="loop" aria-pressed="false">Loop</button>
  <button id="mute" aria-pressed="false">Mute</button>
  <input id="volume" type="range" aria-label="Volume" min="0" max="1" step=".01" value="1">
</footer>
<script type="application/json" id="config">@config@</script>
<script type="application/octet-stream" id="image">@image@</script>
<script type="application/octet-stream" id="pcm">@pcm@</script>
<script>"""

_SCRIPT = r'''"use strict";
const byId = id => document.getElementById(id);
const {width, height, start, duration, rate, frames, channels} = JSON.parse(byId("config").textContent);
const stage = document.querySelector("main"), frame = document.querySelector("iframe");
const seek = byId("seek"), play = byId("play"), loop = byId("loop");
const mute = byId("mute"), volume = byId("volume"), time = byId("time");
function read(id) {
  const encoded = byId(id).textContent;
  if (Uint8Array.fromBase64) return Uint8Array.fromBase64(encoded);
  const text = atob(encoded), bytes = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) bytes[i] = text.charCodeAt(i);
  return bytes;
}

// A separate script-disabled document keeps artwork, CSS, and IDs away from controls.
frame.width = width;
frame.height = height;
const doc = frame.contentDocument;
const xml = new TextDecoder().decode(read("image"));
const svg = doc.importNode(new DOMParser().parseFromString(xml, "image/svg+xml").documentElement, true);
svg.setAttribute("width", width);
svg.setAttribute("height", height);
doc.replaceChild(svg, doc.documentElement);
svg.pauseAnimations();
// Finished CSS animations without forwards fill disappear from getAnimations().
// Keep their handles for backward seeks, but release cancelled animations.
const animations = new Set();
new ResizeObserver(() => {
  const scale = Math.min(stage.clientWidth / width, stage.clientHeight / height);
  frame.style.transform = "translate(-50%,-50%) scale(" + scale + ")";
}).observe(stage);

let ctx, gain, buffer, node, raf, playing = false, resume = false, position = 0;
let startedAt, offset, elapsed;
function prepareAudio() {
  ctx = new AudioContext();
  gain = ctx.createGain();
  gain.connect(ctx.destination);
  setVolume();
  buffer = ctx.createBuffer(2, frames, rate);
  const data = new DataView(read("pcm").buffer);
  const left = buffer.getChannelData(0), right = buffer.getChannelData(1);
  // The rest of the buffer is already zero-filled, including a fully silent cut.
  for (let i = 0, j = 0; j < data.byteLength; i++, j += 4 * channels) {
    left[i] = data.getFloat32(j, true);
    right[i] = channels === 1 ? left[i] : data.getFloat32(j+4, true);
  }
}
function pressed(button) { return button.getAttribute("aria-pressed") === "true"; }
function toggle(button) { button.setAttribute("aria-pressed", String(!pressed(button))); }
function setVolume() {
  if (gain) gain.gain.value = pressed(mute) ? 0 : Number(volume.value);
}
function show(t) {
  position = Math.min(duration, Math.max(0, t));
  const scene = start + position;
  svg.setCurrentTime(scene);
  for (const a of doc.getAnimations()) animations.add(a);
  for (const a of animations) {
    if (a.playState === "idle") { animations.delete(a); continue; }
    if (a.playState !== "paused") a.pause();
    a.currentTime = scene * 1000;
  }
  seek.value = position;
  time.textContent = position.toFixed(3) + " / " + duration.toFixed(3) + " s";
}
function clock() { return ctx ? ctx.currentTime : performance.now() / 1000; }
function outputTime() {
  const current = clock();
  if (!ctx || !ctx.getOutputTimestamp) return current;
  const {contextTime, performanceTime} = ctx.getOutputTimestamp();
  // Before the first output sample the browser can report (0, 0).
  if (contextTime === 0 && performanceTime === 0)
    return current - (ctx.baseLatency || 0) - (ctx.outputLatency || 0);
  if (!Number.isFinite(contextTime) || !Number.isFinite(performanceTime)) return current;
  const estimate = contextTime + (performance.now() - performanceTime) / 1000;
  return Math.min(current, estimate);
}
function now() {
  // Hold the requested offset until the scheduled source reaches the output.
  // Clamp before wrapping so jitter cannot jump back across a loop boundary.
  if (!ctx || ctx.state === "running") elapsed = Math.max(elapsed, outputTime() - startedAt);
  const t = offset + elapsed;
  return pressed(loop) ? t % duration : Math.min(t, duration);
}
function stop(t) {
  cancelAnimationFrame(raf);
  if (node) { node.stop(); node.disconnect(); node = null; }
  playing = false;
  play.textContent = "Play";
  show(t);
}
function tick() {
  const t = now();
  if (t >= duration) return stop(duration);
  show(t);
  raf = requestAnimationFrame(tick);
}
function run(t) {
  stop(t >= duration ? 0 : t);
  if (frames && !ctx) prepareAudio();
  if (ctx) {
    ctx.resume();
    node = ctx.createBufferSource();
    node.buffer = buffer;
    node.loop = pressed(loop);
    node.connect(gain);
  }
  startedAt = clock();
  offset = position;
  elapsed = 0;
  if (node) node.start(startedAt, offset);
  playing = true;
  play.textContent = "Pause";
  tick();
}
play.onclick = () => playing ? stop(now()) : run(position);
byId("replay").onclick = () => run(0);
loop.onclick = () => {
  const t = playing ? now() : position;
  toggle(loop);
  if (playing) run(t);
};
mute.onclick = () => { toggle(mute); setVolume(); };
volume.oninput = setVolume;
seek.oninput = () => {
  if (playing) resume = true;
  stop(Number(seek.value));
};
seek.onchange = () => {
  if (resume) { resume = false; run(Number(seek.value)); }
};
seek.max = duration;
mute.hidden = volume.hidden = !frames;
show(0);
document.querySelector("footer").hidden = !duration;
'''


def player_html(svg, size, clip, check_bytes):
    # Preserve the bits of both signed zeros. Fold identical tracks only.
    pcm = clip.pcm
    bits = pcm.cast("I")
    mono = bits[::2] == bits[1::2]
    config = {
        "width": size[0], "height": size[1], "start": clip.start, "duration": clip.duration,
        "rate": clip.rate, "frames": clip.frames, "channels": 1 if mono else 2,
    }
    script_hash = b64encode(hashlib.sha256(_SCRIPT.encode()).digest()).decode()
    shell = _SHELL.replace("@hash@", script_hash).replace("@config@", json.dumps(config))
    head, rest = shell.encode().split(b"@image@")
    middle, tail = rest.split(b"@pcm@")
    tail += _SCRIPT.encode() + b"</script>\n</html>\n"

    def encoded_length(n):
        return 4 * ((n + 2) // 3)

    byte_count = len(head) + len(middle) + len(tail)
    check_bytes(byte_count + encoded_length(len(svg)) + encoded_length(len(pcm) // (2 if mono else 1)))
    track = bits[::2].tobytes() if mono else pcm
    return b"".join((head, b64encode(svg), middle, b64encode(track), tail))
