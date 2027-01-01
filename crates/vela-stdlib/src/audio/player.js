"use strict";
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
