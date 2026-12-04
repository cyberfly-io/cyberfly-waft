"""Prepare pinned edge models or serve a verified desktop GGUF on loopback."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
from urllib.request import urlopen

CATALOG = json.loads(Path(__file__).with_name("edge-models.json").read_text())


def prepare(directory, model):
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / model["file"]
    if path.is_file():
        with path.open("rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != model["sha256"]:
                raise ValueError(f"Digest mismatch in {path}")
        return path
    url = f"https://huggingface.co/{model['repo']}/resolve/{model['revision']}/{model['file']}"
    with tempfile.NamedTemporaryFile(dir=directory, delete=False) as f:
        tmp = Path(f.name)
    try:
        digest = hashlib.sha256()
        with urlopen(url, timeout=120) as response, tmp.open("wb") as out:
            while block := response.read(1024 * 1024):
                digest.update(block)
                out.write(block)
        if digest.hexdigest() != model["sha256"]:
            raise ValueError(f"Digest mismatch downloading {model['file']}")
        os.replace(tmp, path)
    finally:
        tmp.unlink(missing_ok=True)
    return path


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", choices=CATALOG)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--serve", type=Path, metavar="LLAMA_SERVER")
    args = parser.parse_args()
    model = CATALOG[args.model]
    if args.serve and "port" not in model:
        parser.error("--serve requires a desktop GGUF")
    weights = prepare(args.directory, model)
    if args.serve:
        options = ["--embedding"] if args.model == "embeddinggemma-2" else ["--reasoning", "off"]
        cmd = [str(args.serve.resolve()), "-m", str(weights), "--alias", args.model,
               "--host", "127.0.0.1", "--port", str(model["port"]), "-c", "1024",
               "-t", "2", "-ngl", "0", "--parallel", "1", *options]
        raise SystemExit(subprocess.call(cmd))
    print(weights)
