function add(a, b) { return a + b; }
function invoke(f) { return f(); }
function batch(n) {
  const xs = new Float32Array(n).fill(0.5);
  return xs.length + xs[0] + xs[n - 1];
}

for (const [name, count, operation] of [
  ["scalar", 100000, i => add(i & 31, 22)],
  ["closure", 100000, i => invoke(() => i + 1)],
  ["xyz", 100, () => batch(12288)],
  ["pcm", 100, () => batch(96000)],
]) {
  for (let r = 0; r < 23; r++) {
    let sum = 0;
    const t = process.hrtime.bigint();
    for (let i = 0; i < count; i++) sum += operation(i);
    console.log(name, count, Number(process.hrtime.bigint() - t), sum);
  }
}
