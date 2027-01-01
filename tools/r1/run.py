"""Run from repo root with Python 3. Output stays outside the checkout."""
import json
import os
from pathlib import Path
import shutil
import subprocess as sp
import tempfile

base = '06d126b3ca0da1b381ca14d62f81386f7c9db072'
out = Path(tempfile.mkdtemp(prefix='r1-', dir='/private/tmp'))
print(out, flush=True)
os.environ['CARGO_TARGET_DIR'] = str(out / 'target')
tools = Path(__file__).resolve().parent
bins = {}
for label, sha in [('base', base), ('trial', 'HEAD')]:
    d = out / label
    d.mkdir()
    (d / 'revision').write_bytes(sp.check_output(['git', 'rev-parse', sha]))
    with sp.Popen(['git', 'archive', sha], stdout=sp.PIPE) as src:
        sp.run(['tar', '-xf', '-'], cwd=d, stdin=src.stdout, check=True)
        assert src.wait() == 0
    core = d / 'crates/vela-core'
    pg = core / 'src/program'
    if label == 'base':
        with (pg / 'mod.rs').open('a') as f:
            f.write('\n#[cfg(test)] mod r1;\n')
        code = sp.check_output(
            ['git','show','HEAD:crates/vela-core/src/program/r1.rs'], text=True)
        (pg / 'r1.rs').write_text(code.split('#[test]')[0].replace(
            'self.vm.globals.trial(true).unwrap();',''))
    meter = (tools / 'meter.rs').read_text()
    if label == 'base':
        meter = meter.replace('m.vm.globals.trial(mode == "on").unwrap()', '(0usize,0usize,0usize)')
    with (pg / 'r1.rs').open('a') as f:
        f.write('\n'+meter)
    shutil.copy(tools / 'media.rs', core / 'examples/r1_media.rs')
    for kind, flags in [('meter',['test','--lib','--no-run']), ('media',['build','--example','r1_media'])]:
        log = out / (label + kind + '.log')
        with log.open('w') as f:
            sp.run(['cargo', *flags, '--offline', '-p', 'vela-core','--message-format=json'],cwd=d,stdout=f,check=True)
        bins[label,kind] = next(x['executable'] for x in map(json.loads,log.read_text().splitlines())
                                if x.get('executable') and x['target']['name'] in ('vela_core','r1_media'))
        saved = out / (label + '-' + kind)
        shutil.copy(bins[label,kind], saved)
        bins[label,kind] = saved
        print(label,kind,bins[label,kind],flush=True)

with (out/'data.jsonl').open('w') as f:
    for rep in range(3):
        for work in ['plain','make','ring','named','mixed']:
            for mode in (['off','on'] if rep%2==0 else ['on','off']) + (['dry'] if rep==0 else []):
                binary = bins['base' if mode=='off' else 'trial','meter']
                s = sp.check_output([binary,'--exact','program::r1::meter','--nocapture'],
                                    env=dict(os.environ, WORK=work, MODE=mode), text=True)
                data = json.loads(next(line[5:] for line in s.splitlines() if line.startswith('DATA ')))
                print(json.dumps(dict(data,rep=rep)),file=f,flush=True)
        for label in ['base','trial'] if rep%2==0 else ['trial','base']:
            times=sp.check_output([bins[label,'media']],text=True)
            with (out/'media.tsv').open('a') as g:
                print(label,rep,*times.split(),file=g)
