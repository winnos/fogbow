#!/usr/bin/env python3
"""Regenerate the fixture's npm cache locally."""
import base64
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent
CACHE = ROOT / "_cacache"
REGISTRY = "https://registry.npmjs.org/"
FETCHED_AT_MS = 1796256000000


def digest_path(cache, directory, digest):
    path = cache / directory / digest[:2] / digest[2:4] / digest[4:]
    path.parent.mkdir(parents=True, exist_ok=True)
    return path


def write_packument(packument, spelling, cache=CACHE):
    body = json.dumps(packument, separators=(",", ":")).encode()
    digest = hashlib.sha512(body).digest()
    digest_path(cache, "content-v2/sha512", digest.hex()).write_bytes(body)
    key = f"make-fetch-happen:request-cache:{REGISTRY}{spelling}"
    entry = json.dumps({
        "key": key,
        "integrity": "sha512-" + base64.b64encode(digest).decode(),
        "time": FETCHED_AT_MS,
        "size": len(body),
    }, separators=(",", ":")).encode()
    bucket = digest_path(cache, "index-v5", hashlib.sha256(key.encode()).hexdigest())
    bucket.write_bytes(b"\n" + hashlib.sha1(entry).hexdigest().encode() + b"\t" + entry)


if __name__ == "__main__":
    for path in sorted((ROOT / "packuments").glob("*.json")):
        package = json.loads(path.read_text())
        name = package["name"]
        for spelling in {name, name.replace("/", "%2f"), name.replace("/", "%2F")}:
            write_packument(package, spelling)
