"""From repo root. Build a temporary, instrumented release from committed HEAD."""
import json
import os
from pathlib import Path
import subprocess as sp
import tempfile
import time

out = Path(tempfile.mkdtemp(prefix='vela-r2-', dir='/private/tmp'))
print(out, flush=True)
repo = out / 'src'
repo.mkdir()
sha = sp.check_output(['git','rev-parse','HEAD'], text=True).strip()
(out / 'revision').write_text(sha)
with sp.Popen(['git', 'archive', sha], stdout=sp.PIPE) as src:
    sp.run(['tar', '-xf', '-'], cwd=repo, stdin=src.stdout, check=True)
    assert src.wait() == 0
core = repo / 'crates/vela-core'
p = core / 'src/program/instance.rs'
s = p.read_text()
for old, new in [
    ('pub struct ProgramInstance {','pub struct ProgramInstance { pub pause:u128, off:bool,'),
    ('let mut instance = Self {','let mut instance = Self { pause:0, off:std::env::args().nth(2).unwrap()=="off",'),
    ('self.last_collection = self.vm.maybe_collect();','''
    if self.off { self.last_collection=None; return; }
    let started=std::time::Instant::now();
    self.last_collection=self.vm.maybe_collect();
    if self.last_collection.is_some(){self.pause=started.elapsed().as_nanos();}
    ''')]:
    assert s.count(old) == 1
    s = s.replace(old,new)
p.write_text(s)
meter = (repo/'tools/r1/meter.rs').read_text().split('#[test]')[0]
(core/'examples/r2.rs').write_text(meter+(repo/'tools/r2/meter.rs').read_text())
target = Path(os.getenv('CARGO_TARGET_DIR',out/'target')).resolve()
sp.run(['cargo','build','--locked','--offline','--release','-p','vela-core',
        '--example','r2','--target-dir',target],cwd=repo,check=True)
binary = target/'release/examples/r2'
lock = Path('/tmp/vela-r11-r2-bench.lock')
while True:
    try:
        lock.mkdir()
        break
    except FileExistsError:
        time.sleep(2)
try:
    with (out/'data.jsonl').open('w') as f:
        for rep in range(3):
            for work in ['plain','make','ring','named','mixed','large']:
                for mode in (['off','on'] if rep%2==0 else ['on','off']):
                    print(rep,work,mode,flush=True)
                    data = json.loads(sp.check_output([binary,work,mode]))
                    print(json.dumps(dict(data,rep=rep)),file=f,flush=True)
finally:
    lock.rmdir()
