"""T06. Pass a candidate CLI, optionally followed by a provider-free CLI."""
import json
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
MAIN = '''vela! 0.9;
import * as d3 from "std:3d";
const cam={eye:[0,0,10],fx:100,fy:100,cx:50,cy:50};
svg! "0 0 100 100" {
  const view={...cam,fx:50};
  const before=d3.project(view,[1,0,0]);
  SCENE
  const after=d3.project(view,[1,0,0]);
  circle! $(before[0]) $(after[0]) 1;
  const q=d3.project(cam,[1,0,0]);
  circle! $(q[0]) $(q[1]) 1;
}'''
SCENE = '''d3.scene! camera=$cam {
    d3.point! $({x:1,y:0,z:0,r:3,fill:"red"});
    d3.point! $({x:-1,y:1,z:0,r:3,fill:"blue"});
  }'''


def run(cli, wd, *args, failure=False):
    p = subprocess.run([cli, *args], cwd=wd, capture_output=True)
    if (p.returncode != 0) != failure or p.returncode < 0:
        raise AssertionError((args, p.returncode, p.stderr.decode()))
    return p.stderr.decode()


def render(cli, main, tiny):
    with tempfile.TemporaryDirectory() as tmp:
        wd = Path(tmp)
        if tiny:
            main = main.replace('"std:3d"', '"./tiny.vela"')
            shutil.copy(HERE/"tiny.vela", wd)
        (wd/"main.vela").write_text(main)
        for jobs in (1, 4):
            run(cli, wd, "build", "main.vela", "-j", str(jobs), "-o", f"a{jobs}.vprog")
        assert (wd/"a1.vprog").read_bytes() == (wd/"a4.vprog").read_bytes()
        modules = sorted(wd.glob("*.vela"))
        def unit(src):
            run(cli, wd, "build", "--unit", src.name, "-o", src.stem+".vprog")
        for jobs in (1, 4):
            with ThreadPoolExecutor(jobs) as pool:
                list(pool.map(unit, modules))
            run(cli, wd, "link", *(src.stem+".vprog" for src in modules),
                "-o", f"linked{jobs}.vprog")
            assert (wd/f"linked{jobs}.vprog").read_bytes() == (wd/"a1.vprog").read_bytes()
        if tiny:
            # Same positional arity, incompatible public name. The caller
            # unit must reject the replacement before evaluating the scene.
            original = (wd/"tiny.vela").read_text()
            (wd/"tiny.vela").write_text(original.replace("camera", "lens"))
            unit(wd/"tiny.vela")
            run(cli, wd, "link", "main.vprog", "tiny.vprog", "-o", "bad.vprog", failure=True)
            assert not (wd/"bad.vprog").exists()
            (wd/"tiny.vela").write_text(original)
        def export(path):
            for ext in ("svg", "png"):
                run(cli, wd, "export", path, "--no-cache", "--start", "0",
                    "--manifest", "m."+ext+".json", "-o", "out."+ext)
            manifest = json.loads((wd/"m.svg.json").read_text())
            origins = [o for o in manifest["origins"] if o["name"] == "circle"]
            assert len(origins) == 4 and all(o["line"] > 0 for o in origins)
            if tiny:
                assert all(Path(o["file"]).name == "tiny.vela" for o in origins[:2])
            return tuple((wd/("out."+ext)).read_bytes() for ext in ("svg", "png"))
        outputs = export("main.vela")
        for p in wd.iterdir():
            if p.name != "linked1.vprog":
                p.unlink()
        assert outputs == export("linked1.vprog")
        circles = ET.fromstring(outputs[0]).findall(".//{*}circle")
        assert [(float(c.get("cx")), float(c.get("cy"))) for c in circles] == [
            (60, 50), (40, 40), (55, 55), (60, 50)]
        assert [c.get("fill") for c in circles[:2]] == ["red", "blue"]
        return outputs


def check(cli, provider):
    for alias in ("d3", "lens"):
        for nested in (False, True):
            body = "g! { "+SCENE+" }" if nested else SCENE
            main = MAIN.replace("SCENE", body).replace("d3", alias)
            independent = render(cli, main, True)
            if provider:
                assert independent == render(cli, main, False)
    with tempfile.TemporaryDirectory() as tmp:
        wd = Path(tmp)
        shutil.copy(HERE/"tiny.vela", wd)
        def check_source(src, fail):
            (wd/"main.vela").write_text(src)
            diagnostic = run(cli, wd, "check", "main.vela", failure=fail)
            if fail:
                assert "main.vela:" in diagnostic, diagnostic
        main = MAIN.replace("SCENE", SCENE)
        check_source(main.replace('import * as d3 from "std:3d";', ""), True)
        check_source('vela! 0.9; function space3d(){fragment {circle! 1 2 3;}} svg! {space3d!;}', False)
        check_source('vela! 0.9; svg! { !space3d {} }', True)
        # Legacy order probes now use a spread for their second write.
        # An explicit duplicate must still fail before the first bad value.
        check_source('vela! 0.9; svg!{circle! 1 2 3 data-k=$(1/0) data-k=ok;}', True)
        assert "E_DUP_ATTR" in run(cli, wd, "check", "main.vela", failure=True)
        for name in ("./tiny.vela", "std:3d"):
            check_source(main.replace("std:3d", name).replace("camera=", "typo="), True)
        if not provider:
            check_source(main, True)


if __name__ == "__main__":
    check(Path(sys.argv[1]).resolve(), True)
    if len(sys.argv) > 2:
        check(Path(sys.argv[2]).resolve(), False)
