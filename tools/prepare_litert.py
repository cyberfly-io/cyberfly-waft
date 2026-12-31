"""Prepare the pinned LiteRT-LM C SDK and a Waft-compatible Android AAR."""
import argparse
import hashlib
import os
from pathlib import Path
import struct
import tempfile
from urllib.request import urlretrieve
from zipfile import ZIP_STORED, ZipFile

URL = "https://github.com/google-ai-edge/LiteRT-LM/releases/download/v0.20.1/litert_lm_c_api-1.1.0.zip"
SHA256 = "0868ebc7862bd75dba0199458b03f6cf8daeffb64024ecaef29c763ab1a5157d"


def patch_soname_elf64(data: bytes, soname: bytes) -> bytes:
    """Ensure DT_SONAME and GNU verdef BASE name match `soname` for Android bionic."""
    buf = bytearray(data)
    if buf[:4] != b"\x7fELF" or buf[4] != 2 or buf[5] != 1:
        raise ValueError("Expected little-endian ELF64 shared library")
    e_shoff = struct.unpack_from("<Q", buf, 40)[0]
    e_shentsize, e_shnum = struct.unpack_from("<HH", buf, 58)
    sections = []
    for i in range(e_shnum):
        off = e_shoff + i * e_shentsize
        _, sh_type, _, _, sh_offset, sh_size, sh_link = struct.unpack_from("<IIQQQQI", buf, off)
        sections.append((sh_type, sh_offset, sh_size, sh_link))
    dyn_sec = next(s for s in sections if s[0] == 6)  # SHT_DYNAMIC
    _, dyn_off, dyn_size, dynstr_idx = dyn_sec
    _, str_off, str_size, _ = sections[dynstr_idx]
    dynstr = bytes(buf[str_off : str_off + str_size])
    pos = dynstr.find(soname + b"\x00")
    if pos < 0:
        raise ValueError(f"{soname!r} not found in .dynstr")
    patched = False
    for j in range(0, dyn_size, 16):
        tag, _ = struct.unpack_from("<QQ", buf, dyn_off + j)
        if tag == 0x0E:  # DT_SONAME
            struct.pack_into("<Q", buf, dyn_off + j + 8, pos)
            patched = True
            break
    if not patched:
        for j in range(0, dyn_size, 16):
            tag, _ = struct.unpack_from("<QQ", buf, dyn_off + j)
            if tag == 0x1D:  # DT_RUNPATH -> repurpose slot for DT_SONAME (zero size/align change)
                struct.pack_into("<QQ", buf, dyn_off + j, 0x0E, pos)
                patched = True
                break
    if not patched:
        raise ValueError("Could not find DT_SONAME or DT_RUNPATH slot in .dynamic")
    for sh_type, v_off, _, _ in sections:
        if sh_type == 0x6FFFFFFD:  # SHT_GNU_verdef
            _, vd_flags, _, _, _, vd_aux, _ = struct.unpack_from("<HHHHIII", buf, v_off)
            if vd_flags & 1:  # VER_FLG_BASE
                struct.pack_into("<I", buf, v_off + vd_aux, pos)
    return bytes(buf)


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
    for platform in ("android_arm64", "android_x86_64"):
        so_path = directory / "lib" / platform / "liblitert-lm.so"
        so_path.write_bytes(patch_soname_elf64(so_path.read_bytes(), b"liblitert-lm.so"))
    target = Path(__file__).resolve().parents[1] / "crates/cyberfly-app/android/litert-lm.aar"
    with tempfile.NamedTempFile(dir=target.parent, delete=False) as f:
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
