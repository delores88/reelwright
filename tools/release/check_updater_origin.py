"""Check that a built reelwright.exe carries none of the updater's test seams.

The updater's loopback Marketplace, synthetic keys and other overrides live in
app/src-tauri/src/update_testkit.rs and in `#[cfg(test)]` branches, so they are
compiled only into test builds. This reads a built program's bytes and fails if
any marker of that test code is present, or if the fixed Marketplace origin is
missing. Run it on the release build (and on a debug build: debug builds are
not test builds either). Use python -I.

usage: python -I check_updater_origin.py PATH\\TO\\reelwright.exe [--expect-test-build]
Exit 0 = as expected, 1 = not, 2 = error.
"""
import sys
from pathlib import Path

ORIGIN = b"https://deloresai.com"
# Strings that exist only in the updater's test code.
TEST_ONLY = [
    b"No test update folder is set.",  # update_storage::state_root, cfg(test) branch
    b"reelwright-update-stub-",  # update_testkit::stub_exe
    b"Synthetic verification fixture",  # update_testkit::review_envelope
    b"test-acquisition",  # update_testkit::maps
    b"RWUP-7K2Q",  # update_testkit fake Marketplace approval code
]


def utf16(text: bytes) -> bytes:
    return text.decode("ascii").encode("utf-16-le")


def main() -> int:
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    exe = Path(sys.argv[1])
    expect_test = "--expect-test-build" in sys.argv
    try:
        data = exe.read_bytes()
    except OSError as error:
        print(f"cannot read {exe}: {error}")
        return 2
    found = [m.decode() for m in TEST_ONLY if m in data or utf16(m) in data]
    has_origin = ORIGIN in data
    print(f"{exe.name}: {len(data):,} bytes; origin {'present' if has_origin else 'MISSING'}; test markers found: {found or 'none'}")
    if not has_origin:
        return 1
    if expect_test:
        return 0 if len(found) == len(TEST_ONLY) else 1
    return 0 if not found else 1


if __name__ == "__main__":
    sys.exit(main())
