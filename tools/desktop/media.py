"""Local desktop OCR and speech. Model and runtime files are private to this app."""
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import sysconfig
import tempfile
import urllib.request
import uuid
import venv
import zipfile

def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()

def weights(root, entry):
    folder = entry["repo"].split("/")[-1]
    target = root / "models" / folder / entry["revision"]
    cache = Path(tempfile.gettempdir()) / "cyberfly-verified-intake" / folder / entry["revision"]
    for name, spec in entry["files"].items():
        path = target / name
        path.parent.mkdir(parents=True, exist_ok=True)
        if path.is_file() and path.stat().st_size == spec["bytes"] and digest(path) == spec["sha256"]:
            continue
        local = cache / name
        with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as temp:
            pending = Path(temp.name)
        try:
            source = local.open("rb") if local.is_file() and digest(local) == spec["sha256"] else urllib.request.urlopen(
                f"https://huggingface.co/{entry['repo']}/resolve/{entry['revision']}/{name}",timeout=120)
            with source, pending.open("wb") as output:
                remaining = spec["bytes"]
                while chunk := source.read(1024 * 1024):
                    remaining -= len(chunk)
                    if remaining < 0:
                        raise ValueError(f"Oversized asset {name}")
                    output.write(chunk)
            if remaining or digest(pending) != spec["sha256"]:
                raise ValueError(f"Failed integrity check for {name}")
            os.replace(pending,path)
        finally:
            pending.unlink(missing_ok=True)
    return target

def environment(root, kind):
    directory = root / "runtime" / (kind + "-v1")
    python = directory / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
    marker = directory / "ready"
    if marker.is_file() and python.is_file():
        return python
    venv.EnvBuilder(with_pip=True).create(directory)
    packages = ["ncnn==1.0.20261020","numpy","pillow"] if kind == "ocr" else [
        "phonemizer-fork==3.3.2","espeakng-loader==0.2.4","regex"]
    subprocess.run([python,"-I","-m","pip","install","--disable-pip-version-check",*packages],check=True,stdout=sys.stderr)
    if kind == "mithi":
        subprocess.run([python,"-I",__file__,"frontend"],check=True)
    marker.write_text("ready")
    return python

def frontend():
    rev = "3638bcfb4a32ba0c0953e0fae7bfbfcb48b8c587"
    for name, sha in {"mithi_py.zip":"31372ac7e714a9acc65cc2401cef6da96f0e8f8e78371bb41637c65e4479ef1b",
                      "mithi_en.zip":"a3d205b89d8ab5abaace1767b0c3fcd62ac2c031fe215f138e635c90c80f0cc9"}.items():
        with urllib.request.urlopen(f"https://huggingface.co/spaces/Oomni/mithi-tiny-demo/resolve/{rev}/{name}",timeout=120) as r:
            data = r.read()
        if hashlib.sha256(data).hexdigest() != sha:
            raise ValueError("Frontend integrity check failed")
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            archive.extractall(sysconfig.get_paths()["purelib"])

def recognize(model, folder, filename):
    import ncnn
    import numpy as np
    from PIL import Image
    stem, keys = ("en_PP-OCRv5_mobile_rec","ppocr_keys_en.txt") if model == "pp-ocrv5" else ("PP_OCRv6_small_rec","ppocr_keys_v6.txt")
    with Image.open(filename) as img:
        if img.width * img.height > 16_000_000:
            raise ValueError("Image exceeds 16 megapixels")
        width = max(1,min(2048,round(img.width * 48 / img.height)))
        pixels = np.asarray(img.convert("RGB").resize((width,48)),dtype=np.float32)
    net = ncnn.Net()
    net.opt.num_threads = 2
    if net.load_param(str(folder/(stem+".param"))) or net.load_model(str(folder/(stem+".bin"))):
        raise ValueError("Failed to open OCR weights")
    ex = net.create_extractor()
    tensor = np.ascontiguousarray((pixels.transpose(2,0,1)-127.5)/127.5)
    mat = ncnn.Mat(tensor)
    if ex.input("input",mat):
        raise ValueError("Failed to set OCR input")
    status, result = ex.extract("output")
    if status:
        raise ValueError("OCR execution failed")
    labels = (folder/keys).read_text(encoding="utf-8").splitlines()
    scores = np.asarray(result).reshape(-1,len(labels))
    ids = scores.argmax(-1).tolist()
    return "".join(labels[k] for i,k in enumerate(ids) if k and (i==0 or k!=ids[i-1]))

def main():
    if sys.argv[1] == "frontend":
        return frontend()
    if sys.argv[1] == "recognize":
        print(recognize(sys.argv[2],Path(sys.argv[3]),sys.argv[4]))
        return
    root, model, helper = Path(sys.argv[1]),sys.argv[2],Path(sys.argv[3])
    text = sys.stdin.buffer.read().decode("utf-8").strip()
    catalog = json.loads(Path(__file__).with_name("models.json").read_text())
    if model.startswith("pp-ocr") and not Path(text).is_file():
        raise ValueError("Enter the path to a cropped text-line image")
    if not model.startswith("pp-ocr") and not helper.is_file():
        raise ValueError("Missing desktop_speech helper beside the desktop executable")
    directory = weights(root,catalog[model])
    if model.startswith("pp-ocr"):
        python = environment(root,"ocr")
        subprocess.run([python,"-I","-X","utf8",__file__,"recognize",model,directory,text],check=True)
        return
    env = os.environ.copy()
    if model == "mithi-tiny":
        env["CYBERFLY_MITHI_PYTHON"] = str(environment(root,"mithi"))
        directory = directory / "onnx"
        for source in directory.glob("*.gz"):
            with gzip.open(source,"rb") as src, tempfile.NamedTemporaryFile(dir=directory,delete=False) as dst:
                shutil.copyfileobj(src,dst)
            os.replace(dst.name,source.with_suffix(""))
    output = root / "speech" / (model+"-"+uuid.uuid4().hex+".wav")
    output.parent.mkdir(exist_ok=True,parents=True)
    subprocess.run([helper,model,directory,output],input=text.encode(),env=env,check=True)
    print(output)
if __name__ == "__main__":
    main()
