"""Offline structural verification, never execute a release binary."""
from __future__ import annotations
import argparse, hashlib, json, os, struct, zipfile, zlib
from pathlib import Path

def sha(data):
    return hashlib.sha256(data).hexdigest()

def validate_pe(data):
    if data[:2] != b"MZ" or len(data)<64:
        raise ValueError("missing DOS header")
    off=struct.unpack_from("<I",data,60)[0]
    if data[off:off+4]!=b"PE\0\0" or struct.unpack_from("<H",data,off+4)[0]!=0x8664:
        raise ValueError("expected PE x86_64")
    if struct.unpack_from("<H",data,off+24)[0]!=0x20B:
        raise ValueError("expected PE32+")

def check_source_graph(dep_info):
    text = dep_info.read_text(encoding="utf-8-sig").replace(chr(92), "/")
    required = {
        "rc-net": ["public_http", "public_config", "public_types", "public_bridge", "public_selftest"],
        "rc-core": ["public_auth", "public_api", "public_models", "oauth"],
        "rc-ui": ["public_state","views/public_auth_view","views/settings_view/public_network"],
        "rc-ui-core": ["public_hub","public_net_draft"],
        "rc-audio": ["public_streamer"],
    }
    legacy = {
        "rc-net": ["http","config","strategy","selftest","desync","doh","cf_edge","bridge"],
        "rc-core": ["auth","api","models"],
        "rc-ui": ["state","views/auth_view","views/settings_view/network"],
        "rc-ui-core": ["hub","net_draft"],
        "rc-audio": ["streamer"],
    }
    flatten = lambda groups: sorted(f"crates/{crate}/src/{name}.rs" for crate,names in groups.items() for name in names)
    if any(path not in text for path in flatten(required)):
        raise ValueError("Cargo input graph lacks required public-only modules")
    if any(path in text for path in flatten(legacy)):
        raise ValueError("Cargo input graph includes superseded modules; do not distribute")

def main():
    parser=argparse.ArgumentParser()
    parser.add_argument("release",type=Path)
    parser.add_argument("target",type=Path)
    args=parser.parse_args()
    check_source_graph(args.target / "release" / "rustsound.d")
    app=(args.release/"rustsound.exe").read_bytes()
    setup=(args.release/"Rustsound-Setup.exe").read_bytes()
    for data in (app,setup):
        validate_pe(data)
        # Exact personal-path scan only; no claim that the artifact contains no arbitrary secrets.
        home=os.environ.get("USERPROFILE","")
        if home and any(x.encode(enc).lower() in data.lower() for x in (home,home.replace(chr(92),"/")) for enc in ("utf-8","utf-16le")):
            raise ValueError("personal build path found; withhold artifact")
    with zipfile.ZipFile(args.release/"Rustsound-Portable.zip") as archive:
        if sorted(archive.namelist())!=["portable.flag","rustsound.exe"] or archive.read("portable.flag") or archive.read("rustsound.exe")!=app:
            raise ValueError("portable archive differs from candidate")
    matches=[]
    build_root = args.target / "release" / "build"
    payloads = {p for d in build_root.glob("rc-installer*") if d.is_dir() for p in d.rglob("payload.bin")}
    for p in sorted(payloads):
        blob=p.read_bytes()
        if blob and blob in setup and zlib.decompress(blob,-zlib.MAX_WBITS)==app:
            matches.append(p)
    if not matches:
        raise ValueError("Setup does not contain the tested EXE payload")
    manifest=json.loads((args.release/"release-manifest.json").read_text(encoding="utf-8-sig"))
    for entry in manifest["artifacts"]:
        data=(args.release/entry["file"]).read_bytes()
        if sha(data)!=entry["sha256"].lower() or len(data)!=entry["bytes"]:
            raise ValueError("manifest hash/length mismatch")
    print("Verified: enforced public-only Cargo input graph, x64 PE, Portable exactly two entries, embedded Setup payload equals EXE, manifest hashes and lengths, no exact local home path.")
if __name__=="__main__":
    main()
