"""T08 CLI check. The separate m1 acceptance still checks native pixels, provenance and PCM."""
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import wave

suite = Path(__file__).resolve().parents[2]/"benchmarks/m1"
if not all((suite/name).is_file() for name in ("accept.py", "oracle.py")):
    raise SystemExit("T08 requires the local M1 suite in benchmarks/m1/ (see tools/migration/README.md)")
sys.path.insert(0, str(suite))
from accept import offline
from oracle import COLORS, COUNT, EDITS, FPS, pose, require, sha


def check(cli, source):
    with TemporaryDirectory() as tmp:
        for edit in ("base", "color", "pitch"):
            folder = Path(tmp, edit)
            folder.mkdir()
            main = (source/"main.vela").read_text()
            if edit != "base":
                before, after = EDITS[edit]
                require(main.count(before) == 1, edit)
                main = main.replace(before, after)
            with TemporaryDirectory() as src:
                Path(src, "main.vela").write_text(main)
                Path(src, "beat.vela").write_bytes((source/"beat.vela").read_bytes())
                for stem in ("main", "beat"):
                    subprocess.run([cli, "build", "--unit", stem+".vela", "-o", folder/(stem+".vprog")],
                                   cwd=src, check=True)
            subprocess.run([cli, "link", "main.vprog", "beat.vprog", "-o", "app.vprog"],
                           cwd=folder, check=True)
            for stem in ("main", "beat"):
                (folder/(stem+".vprog")).unlink()
            def export(name, *options):
                offline([cli, "export", "app.vprog", "--no-cache", "-o", name, *options], folder)
                return (folder/name).read_bytes()
            export("audio.wav", "--manifest", "manifest.json")
            events = json.loads((folder/"manifest.json").read_text())["audio"]["events"]
            require([(e["start_frame"], e["frames"]) for e in events] ==
                    [(24000, 6000), (48000, 6000), (72000, 6000)], "schedule")
            with wave.open(str(folder/"audio.wav")) as wav:
                require(wav.getparams()[:4] == (2, 2, 48000, 96000), "WAV format")
                pcm = wav.readframes(96000)
                require(len(pcm) == 384000, "truncated PCM")
            colors = (COLORS[0], EDITS["color"][1], COLORS[2]) if edit == "color" else COLORS
            frames = []
            for k in range(COUNT):
                args = ("--start", str(k/FPS))
                pose(export("pose.svg", *args), k, colors)
                frames.append(sha(export("pose.png", *args)))
            if edit == "base":
                reference, original = frames, pcm
            elif edit == "color":
                require(original == pcm and frames[24] != reference[24], "color locality")
            else:
                a, b = 48000*4, 54000*4
                require(reference == frames and original[:a] == pcm[:a] and original[b:] == pcm[b:]
                        and original[a:b] != pcm[a:b], "pitch locality")
            print(edit, "frames", len(frames), "png24", frames[24], "pcm16", sha(pcm), flush=True)


if __name__ == "__main__":
    check(Path(sys.argv[1]).resolve(), Path(sys.argv[2]))
