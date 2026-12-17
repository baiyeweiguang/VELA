"""Pinned CPU-only tokenizers. Preparation is explicit, counting is offline."""

from __future__ import annotations

import hashlib
import json
import os
import tarfile
from functools import lru_cache
from importlib.util import find_spec
from io import BytesIO
from pathlib import Path
from urllib.request import urlopen

CACHE = Path(os.getenv("VELA_TOKENIZERS", ".cache/vela-tokenizers"))
REGISTRY = "https://registry.npmjs.org/"
# tarball revision, SHA-256 of the tarball and of the extracted tokenizer
OPENAI = (
    "tiktoken/-/tiktoken-1.0.22.tgz",
    "55c339e756fdb17604f7c7e3eb35d2bcbffe4d960e8096e50285d1cefa51dd90",
)
FILES = {
    "o200k_base": (*OPENAI, "446a9538cb6c348e3516120d7c08b09f57c36495e2acfffe59a5bf8b0cfb1a2d"),
    "cl100k_base": (*OPENAI, "223921b76ee99bde995b7ff738513eef100fb51d18c93597a113bcffe865b2a7"),
    "Qwen3": (
        "@lenml/tokenizer-qwen3/-/tokenizer-qwen3-3.7.2.tgz",
        "c2b155e0a992e33b950ff75fd5d8b1e2a19f65da5d4cfc03897fe54eecd42da4",
        "aeb13307a71acd8fe81861d94ad54ab689df773318809eed3cbe794b4492dae4",
    ),
    "DeepSeek-V3": (
        "@lenml/tokenizer-deepseek_v3/-/tokenizer-deepseek_v3-3.7.2.tgz",
        "b70577e9bc88029325cb6259b7d3cb5cb3be30356da7220dad39baa24a074e14",
        "621ac2e32d0dba658404412318818aaa8ce8cda492e59830109d8da6b517fb41",
    ),
}


def sha(data):
    return hashlib.sha256(data).hexdigest()


def asset(name):
    if name.endswith("_base"):
        url = f"https://openaipublic.blob.core.windows.net/encodings/{name}.tiktoken"
        return CACHE / hashlib.sha1(url.encode()).hexdigest()
    return CACHE / (name + ".json")


def prepare():
    """Read only data files from pinned archives. Never install or run package scripts."""
    CACHE.mkdir(parents=True, exist_ok=True)
    archives = {}
    for name, (path, archive_hash, digest) in FILES.items():
        target = asset(name)
        if target.is_file() and sha(target.read_bytes()) == digest:
            continue
        if path not in archives:
            with urlopen(REGISTRY + path, timeout=90) as response:
                payload = response.read()
            if sha(payload) != archive_hash:
                raise ValueError(f"{path} archive checksum mismatch")
            archives[path] = payload
        with tarfile.open(fileobj=BytesIO(archives[path]), mode="r:gz") as archive:
            if name.endswith("_base"):
                info = json.load(archive.extractfile(f"package/encoders/{name}.json"))
                tokens = info["bpe_ranks"].split()[2:]
                data = "".join(f"{t} {i}\n" for i, t in enumerate(tokens)).encode()
            else:
                data = archive.extractfile("package/models/tokenizer.json").read()
        if sha(data) != digest:
            raise ValueError(f"{name} vocabulary checksum mismatch")
        target.write_bytes(data)


def _require(*libraries):
    for library in libraries:
        if find_spec(library) is None:
            raise ImportError(f"Missing {library}. Install vela-svg[optimize]")


@lru_cache(maxsize=4)
def tokenizer(name):
    if name not in FILES:
        raise ValueError(f"Unknown tokenizer {name}")
    target = asset(name)
    if not target.is_file() or sha(target.read_bytes()) != FILES[name][2]:
        raise ValueError(f"No verified tokenizer data for {name}. Run python -m vela.tools.token_count")
    if name.endswith("_base"):
        _require("tiktoken")
        import tiktoken

        old = os.environ.get("TIKTOKEN_CACHE_DIR")
        try:
            os.environ["TIKTOKEN_CACHE_DIR"] = str(CACHE.resolve())
            encoder = tiktoken.get_encoding(name)
        finally:
            if old is None:
                del os.environ["TIKTOKEN_CACHE_DIR"]
            else:
                os.environ["TIKTOKEN_CACHE_DIR"] = old
        library = "tiktoken/" + tiktoken.__version__

        def count(text):
            return len(encoder.encode_ordinary(text))
    else:
        _require("tokenizers")
        import tokenizers

        encoder = tokenizers.Tokenizer.from_file(str(target))
        library = "tokenizers/" + tokenizers.__version__

        def count(text):
            return len(encoder.encode(text, add_special_tokens=False).ids)

    return count, {
        "name": name,
        "library": library,
        "revision": FILES[name][0],
        "sha256": FILES[name][2],
        "special_tokens_added": False,
    }


def main(argv=None):
    import argparse

    cli = argparse.ArgumentParser(
        prog="python -m vela.tools.token_count",
        description="Download and verify pinned vocabularies for offline token counting.",
    )
    cli.parse_args(argv)
    try:
        _require("tiktoken", "tokenizers")
        prepare()
        for name in FILES:
            print(json.dumps(tokenizer(name)[1]))
    except (OSError, ValueError, ImportError, KeyError, tarfile.TarError) as error:
        cli.error(str(error))


if __name__ == "__main__":
    main()
