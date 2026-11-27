"""Proves the staged component manager accepts exactly the staged download catalog.

    python -I tools/release/check_catalog_pin.py STAGE_DIR [--app-version VERSION]

STAGE_DIR holds rw-components.exe and components/vendor.windows-x64.json as build.ps1 stages
them (they become <install>/bin/ in the installer). A release built without
RW_COMPONENT_PUBLIC_KEY_HEX pins the catalog's SHA-256 (crates/rw-components/build.rs) and is
given `-` for the signature. If a signature file is staged beside the catalog, the manager must
be a build with a publisher key and is given that file (docs/RELEASE-KEYS.md, "Later").

Every check must hold:
  1. `plan CATALOG SIGNATURE` exits 0 with the app's own version (tauri.conf.json by default);
  2. `list` reports trust "pinned" (or "production" with a staged signature) and a catalogSha256
     equal to the staged bytes' SHA-256;
  3. a copy with one byte changed (the JSON stays valid) is refused, nothing printed on stdout,
     for the pin's (or the signature's) reason.
Writes STAGE_DIR/catalog-check.json, which gen_release.mjs requires. Exit 0 when all hold.
Never reads or writes key material.
"""

import hashlib
import json
import pathlib
import shutil
import subprocess
import sys
import tempfile

REPO = pathlib.Path(__file__).resolve().parents[2]
CATALOG = "components/vendor.windows-x64.json"
SIGNATURE = "components/vendor.windows-x64.sig"
NO_WINDOW = 0x08000000 if sys.platform == "win32" else 0
PINNED_REASON = "accepts only the download catalog it was built with"
SIGNED_REASON = "signature rejected"


def sha256(path: pathlib.Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run(manager: pathlib.Path, version: str, op: str, catalog: pathlib.Path, signature: str):
    return subprocess.run(
        [str(manager), "--app-version", version, op, str(catalog), signature],
        capture_output=True,
        stdin=subprocess.DEVNULL,
        timeout=60,
        creationflags=NO_WINDOW,
    )


def altered(data: bytes) -> bytes:
    """One byte changed inside the first purpose text, so the JSON stays valid."""
    at = data.index(b'"purpose":') + len(b'"purpose":')
    at = data.index(b'"', at) + 1
    while not (65 <= data[at] <= 90 or 97 <= data[at] <= 122):  # an ASCII letter
        at += 1
    return data[:at] + bytes([data[at] ^ 0x20]) + data[at + 1 :]


def main(argv: list[str]) -> int:
    args = list(argv)
    version = None
    if "--app-version" in args:
        i = args.index("--app-version")
        version = args[i + 1]
        del args[i : i + 2]
    if len(args) != 1:
        print(__doc__.strip().splitlines()[2].strip(), file=sys.stderr)
        return 2
    stage = pathlib.Path(args[0]).resolve()
    if version is None:
        conf = json.loads((REPO / "app/src-tauri/tauri.conf.json").read_text(encoding="utf-8"))
        version = conf["version"]
    manager = stage / "rw-components.exe"
    catalog = stage / CATALOG
    staged_sig = stage / SIGNATURE
    problems = []
    for need in (manager, catalog):
        if not need.is_file():
            problems.append(f"{need} is not staged")
    if problems:
        for p in problems:
            print(f"CATALOG CHECK FAILED: {p}", file=sys.stderr)
        return 1

    signature = str(staged_sig) if staged_sig.is_file() else "-"
    expected_trust = "production" if staged_sig.is_file() else "pinned"
    digest = sha256(catalog)
    record = {
        "catalog": CATALOG,
        "catalogSha256": digest,
        "manager": "rw-components.exe",
        "managerSha256": sha256(manager),
        "appVersion": version,
        "signature": SIGNATURE if staged_sig.is_file() else None,
        "expectedTrust": expected_trust,
    }

    plan = run(manager, version, "plan", catalog, signature)
    record["accepted"] = plan.returncode == 0
    if plan.returncode != 0:
        why = plan.stderr.decode("utf-8", "replace").strip()
        problems.append(f"the staged catalog was refused (exit {plan.returncode}): {why}")
        if expected_trust == "pinned" and "no signature file was given" in why:
            problems.append(
                "rw-components.exe checks signatures (a debug build, or one built with "
                "RW_COMPONENT_PUBLIC_KEY_HEX): stage a release build made without the variable, or "
                "stage the catalog's signature (docs/RELEASE-KEYS.md)"
            )
    else:
        record["generation"] = json.loads(plan.stdout)["generation"]

    listing = run(manager, version, "list", catalog, signature)
    if listing.returncode == 0:
        listed = json.loads(listing.stdout)
        record["trust"] = listed.get("trust")
        record["listedCatalogSha256"] = listed.get("catalogSha256")
        if listed.get("trust") != expected_trust:
            problems.append(f"list reports trust {listed.get('trust')!r}, expected {expected_trust!r}")
        if listed.get("catalogSha256") != digest:
            problems.append(f"list reports catalogSha256 {listed.get('catalogSha256')}, the staged bytes are {digest}")
        if expected_trust == "pinned" and "signingKeyId" in listed:
            problems.append("a pinned listing names a signing key")
    else:
        problems.append(f"list failed (exit {listing.returncode}): {listing.stderr.decode('utf-8', 'replace').strip()}")

    with tempfile.TemporaryDirectory(prefix="rw-catalog-check-") as tmp:
        changed = pathlib.Path(tmp) / "vendor.windows-x64.json"
        changed.write_bytes(altered(catalog.read_bytes()))
        json.loads(changed.read_bytes())  # still valid JSON: the refusal is the pin's or the signature's
        sig_arg = "-"
        if staged_sig.is_file():
            sig_arg = str(pathlib.Path(tmp) / "vendor.windows-x64.sig")
            shutil.copyfile(staged_sig, sig_arg)
        refused = run(manager, version, "plan", changed, sig_arg)
        why = refused.stderr.decode("utf-8", "replace").strip()
        reason = PINNED_REASON if expected_trust == "pinned" else SIGNED_REASON
        record["alteredSha256"] = sha256(changed)
        record["alteredRejected"] = refused.returncode != 0 and not refused.stdout and reason in why
        record["alteredError"] = why
        if not record["alteredRejected"]:
            problems.append(f"a one-byte change was not refused for the expected reason (exit {refused.returncode}): {why}")

    record["ok"] = not problems
    (stage / "catalog-check.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    for p in problems:
        print(f"CATALOG CHECK FAILED: {p}", file=sys.stderr)
    if not problems:
        print(
            f"catalog check: {CATALOG} SHA-256 {digest} accepted by rw-components.exe (trust {record['trust']}, "
            f"generation {record.get('generation')}, app {version}); a one-byte change refused: {why}"
        )
    return 0 if not problems else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
