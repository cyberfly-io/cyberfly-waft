"""Prepare the pinned LiteRT-LM C SDK and a Waft-compatible Android AAR."""
import argparse
import hashlib
import os
from pathlib import Path
import tempfile
from urllib.request import urlretrieve
from zipfile import ZIP_STORED, ZipFile

URL = "https://github.com/google-ai-edge/LiteRT-LM/releases/download/v0.20.1/litert_lm_c_api-1.1.0.zip"
SHA256 = "0868ebc7862bd75dba0199458b03f6cf8daeffb64024ecaef29c763ab1a5157d"


def prepare(directory):
    directory.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=directory) as tmp:
        archive = Path(tmp) / "sdk.zip"
        urlretrieve(URL, archive)
        with archive.open("rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != SHA256:
                raise ValueError("LiteRT SDK digest mismatch")
        with ZipFile(archive) as sdk:
            sdk.extractall(directory)
    target = Path(__file__).resolve().parents[1] / "crates/cyberfly-app/android/litert-lm.aar"
    with tempfile.NamedTemporaryFile(dir=target.parent, delete=False) as f:
        pending = Path(f.name)
    try:
        with ZipFile(pending, "w", compression=ZIP_STORED) as aar:
            aar.writestr("AndroidManifest.xml", '<manifest package="io.cyberfly.litert" />')
            for abi, platform in [("arm64-v8a", "android_arm64"), ("x86_64", "android_x86_64")]:
                aar.write(directory / "lib" / platform / "liblitert-lm.so", f"jni/{abi}/liblitert-lm.so")
        os.replace(pending, target)
    finally:
        pending.unlink(missing_ok=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    prepare(parser.parse_args().directory)
