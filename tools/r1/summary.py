"""Summarize run.py's directory. Times are monotonic wall time."""
import json
from math import ceil
from pathlib import Path
from statistics import median
import sys

root = Path(sys.argv[1])
data = [json.loads(line) for line in (root / 'data.jsonl').read_text().splitlines()]
assert len(data) == 35
print('name calls off_B on_pre_B on_post_B off_RSS_KiB on_pre_KiB on_post_KiB dry/candidates reachable cuts cumulative off_calls_s on_calls_s')
for name in ['plain', 'make', 'ring', 'named', 'mixed']:
    runs = [x for x in data if x['name'] == name]
    off, on, dry = [[x for x in runs if x['mode'] == mode] for mode in ['off', 'on', 'dry']]
    assert len(off) == len(on) == 3 and len(dry) == 1
    for i in range(3):
        def metric(group, col):
            return median(x['rows'][i][col] for x in group)

        row = on[0]['rows'][i]
        n = row[0]
        assert all(x['rows'][i][5] == row[5] for x in on)
        print(name, n, metric(off, 1), metric(on, 1), metric(on, 2), metric(off, 3),
              metric(on, 3), metric(on, 4), dry[0]['rows'][i][5], row[5], row[6],
              round(n * 1e9 / metric(off, 7)), round(n * 1e9 / metric(on, 7)))
    pauses = sorted(t for x in on for t in x['pauses'])
    assert len(pauses) == 300
    print('pause_ms p50/95/99/max', *[round(pauses[ceil(q * len(pauses))-1]/1e6, 4)
                                     for q in [.5, .95, .99, 1]])
    for g in [off, on]:
        print(g[0]['mode'], 'closed_B', [x['closed'] for x in g], 'start/end_KiB',
              median(x['rss0'] for x in g), median(x['rssEnd'] for x in g))
lines = (root/'media.tsv').read_text().splitlines()
for label in ['base', 'trial']:
    samples = [int(t)/2e6 for line in lines if line.startswith(label) for t in line.split()[2:]]
    assert len(samples) == 15
    print(label, 'media_us min/median/max', min(samples), median(samples), max(samples))
