#!/usr/bin/env python3
"""Regenerate THIRD_PARTY_NOTICES.md and dependency-licenses/ from Cargo.lock (needs a populated cargo registry)."""
import json, shutil, subprocess, pathlib, re
root = pathlib.Path(__file__).resolve().parent.parent
meta = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--locked"], cwd=root))
out = root / "dependency-licenses"
shutil.rmtree(out, ignore_errors=True); out.mkdir()
rows, missing = [], []
for p in sorted(meta["packages"], key=lambda p: (p["name"], p["version"])):
    if p["source"] is None: continue  # workspace crates
    rows.append(f"| {p['name']} | {p['version']} | {p['license'] or 'see files'} |")
    src = pathlib.Path(p["manifest_path"]).parent
    files = [f for f in src.iterdir() if f.is_file() and re.match(r"(?i)(licen[sc]e|copying|notice|unlicense)", f.name)]
    if not files: missing.append(p["name"])
    for f in files:
        d = out / f"{p['name']}-{p['version']}"; d.mkdir(exist_ok=True); shutil.copy(f, d / f.name)
(root / "THIRD_PARTY_NOTICES.md").write_text(
    "# Third-party notices\n\nWise bundles these Rust crates under their own licenses. Full license texts are in `dependency-licenses/`.\n\n"
    "| Crate | Version | License |\n|---|---|---|\n" + "\n".join(rows) + "\n"
    + (f"\nCrates with no license file in their package (license is the SPDX expression above): {', '.join(missing)}\n" if missing else ""))
print(len(rows), "crates;", len(missing), "without a license file")
