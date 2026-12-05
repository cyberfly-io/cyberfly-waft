"""Build the speech helper from a pinned CyberFly runtime into the app executable directory."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

REV = "b0b3fae41f926b78dc3528c21da2c8e1568ec4ba"
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("output", type=Path)
parser.add_argument("--source", default="https://github.com/cyberfly-io/cyberfly-rust-node.git")
parser.add_argument("--debug", action="store_true")
args = parser.parse_args()
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    subprocess.run(["git", "init", "-q", root], check=True)
    subprocess.run(["git", "-C", root, "fetch", "--depth=1", args.source, REV], check=True)
    subprocess.run(["git", "-C", root, "checkout", "--detach", REV], check=True)
    shutil.copy(Path(__file__).with_name("desktop_speech.rs"), root / "examples")
    target = Path(os.getenv("CARGO_TARGET_DIR", root / "target")).resolve()
    subprocess.run(["cargo", "build", "--locked", "--target-dir", target, "--example", "desktop_speech",
                    *([] if args.debug else ["--release"])], cwd=root, check=True)
    name = "desktop_speech.exe" if os.name == "nt" else "desktop_speech"
    directory = target / ("debug" if args.debug else "release")
    args.output.mkdir(parents=True, exist_ok=True)
    shutil.copy2(directory / "examples" / name, args.output / name)
    for library in (directory / "examples").glob("onnxruntime*.dll"):
        shutil.copy2(library, args.output / library.name)
