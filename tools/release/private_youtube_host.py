"""Private Windows release resources. The build retrieves the credential after Cargo exits."""
import argparse
import csv
import ctypes as c
from ctypes import wintypes as w
from contextlib import contextmanager
import hashlib
import os
from pathlib import Path
import re
import shutil
import stat
import struct
import subprocess
import sys


SLOT = "Reelwright/build/youtube-client-secret"
RESOURCE = 31051
RCDATA = 10
MAGIC = b"RWYT1\0"
k = c.WinDLL("kernel32", use_last_error=True)
a = c.WinDLL("advapi32", use_last_error=True)


def api(dll, name, result, *args):
    fn = getattr(dll, name)
    fn.restype, fn.argtypes = result, args
    return fn


class Credential(c.Structure):
    _fields_ = [
        ("flags", w.DWORD), ("kind", w.DWORD), ("target", w.LPWSTR),
        ("comment", w.LPWSTR), ("written", w.FILETIME), ("size", w.DWORD),
        ("blob", c.POINTER(c.c_ubyte)), ("persist", w.DWORD), ("count", w.DWORD),
        ("attributes", w.LPVOID), ("alias", w.LPWSTR), ("user", w.LPWSTR),
    ]


class Security(c.Structure):
    _fields_ = [("length", w.DWORD), ("descriptor", w.LPVOID), ("inherit", w.BOOL)]


read = api(a, "CredReadW", w.BOOL, w.LPCWSTR, w.DWORD, w.DWORD, c.POINTER(c.POINTER(Credential)))
free = api(a, "CredFree", None, w.LPVOID)
begin = api(k, "BeginUpdateResourceW", w.HANDLE, w.LPCWSTR, w.BOOL)
update = api(k, "UpdateResourceW", w.BOOL, w.HANDLE, w.LPVOID, w.LPVOID, w.WORD, w.LPVOID, w.DWORD)
end = api(k, "EndUpdateResourceW", w.BOOL, w.HANDLE, w.BOOL)
load = api(k, "LoadLibraryExW", w.HMODULE, w.LPCWSTR, w.HANDLE, w.DWORD)
find = api(k, "FindResourceExW", w.HRSRC, w.HMODULE, w.LPVOID, w.LPVOID, w.WORD)
size = api(k, "SizeofResource", w.DWORD, w.HMODULE, w.HRSRC)
resource = api(k, "LoadResource", w.HGLOBAL, w.HMODULE, w.HRSRC)
lock = api(k, "LockResource", w.LPVOID, w.HGLOBAL)
unload = api(k, "FreeLibrary", w.BOOL, w.HMODULE)


def require(condition, text):
    if not condition:
        raise ValueError(text)


def private_stage(stage, *, create):
    # A private build never targets a synced folder, a mapped drive or a shared Cargo target.
    stage = Path(os.path.abspath(stage))
    base = Path(os.path.abspath(os.environ["LOCALAPPDATA"]))
    require(stage.parent == base / "Reelwright" and re.fullmatch(r"private-youtube-[A-Za-z0-9_-]+", stage.name)
            and re.fullmatch(r"[A-Za-z]:", base.drive), "Private stage must be a fresh LOCALAPPDATA/Reelwright/private-youtube-NAME directory.")
    drive_type = api(k, "GetDriveTypeW", w.UINT, w.LPCWSTR)
    require(drive_type(base.anchor) == 3, "Private release needs a local fixed drive.")
    for path in [base, *base.parents]:
        require(not path.lstat().st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT, "Invalid private release parent.")
    stage.parent.mkdir(exist_ok=True)
    require(not stage.parent.lstat().st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT, "Invalid private release parent.")
    if create:
        whoami = Path(os.environ["SystemRoot"]) / "System32/whoami.exe"
        row = subprocess.check_output([whoami, "/user", "/fo", "csv", "/nh"], text=True).strip()
        sid = next(csv.reader([row]))[-1]
        require(re.fullmatch(r"S-1-[0-9-]+", sid), "Private directory owner unavailable.")
        descriptor = w.LPVOID()
        convert = api(a, "ConvertStringSecurityDescriptorToSecurityDescriptorW", w.BOOL, w.LPCWSTR, w.DWORD, c.POINTER(w.LPVOID), w.LPVOID)
        require(convert(f"D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)", 1, c.byref(descriptor), None), "Private directory security unavailable.")
        try:
            attrs = Security(c.sizeof(Security), descriptor, False)
            mkdir = api(k, "CreateDirectoryW", w.BOOL, w.LPCWSTR, c.POINTER(Security))
            require(mkdir(str(stage), c.byref(attrs)), "Private stage must be a new directory.")
        finally:
            api(k, "LocalFree", w.HLOCAL, w.HLOCAL)(descriptor)
    require(stage.is_dir() and not stage.lstat().st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT, "Invalid private stage.")
    return stage


def unsigned_pe(source):
    with source.open("rb") as f:
        require(f.read(2) == b"MZ", "Expected a Windows native host.")
        f.seek(60)
        pe, = struct.unpack("<I", f.read(4))
        f.seek(pe)
        require(f.read(4) == b"PE\0\0", "Invalid Windows native host.")
        f.seek(pe + 24)
        fmt, = struct.unpack("<H", f.read(2))
        require(fmt in (0x10B, 0x20B), "Invalid Windows native host.")
        directory = pe + 24 + (112 if fmt == 0x20B else 96)
        f.seek(directory - 4)
        count, = struct.unpack("<I", f.read(4))
        if count > 4:
            f.seek(directory + 4 * 8)
            require(f.read(8) == bytes(8), "Private release requires the unsigned linked host.")


def matches_resource(path, expected):
    module = load(str(path), None, 0x60)  # AS_DATAFILE_EXCLUSIVE | AS_IMAGE_RESOURCE; no PE code runs.
    require(module, "Cannot inspect native host resources.")
    try:
        item = find(module, RCDATA, RESOURCE, 0)
        if not item:
            require(c.get_last_error() in (1812, 1813, 1814, 1815), "Cannot inspect the native credential resource.")
            return expected is None
        if expected is None or size(module, item) != len(expected):
            return False
        data = lock(resource(module, item))
        require(data, "Cannot read the native credential resource.")
        got = (c.c_ubyte * len(expected)).from_address(data)
        return all(a == b for a, b in zip(got, expected))
    finally:
        unload(module)


def embed(source, dest, public_id, user, wide):
    require(user == public_id and len(public_id) <= 256 and
            re.fullmatch(r"[A-Za-z0-9._-]+[.]apps[.]googleusercontent[.]com", public_id), "Stored registration does not match the native public client.")
    require(0 < len(wide) <= 1024 and len(wide) % 2 == 0, "Invalid desktop client registration.")
    unsigned_pe(source)
    require(matches_resource(source, None), "The Cargo host already carries a private registration.")
    payload = bytearray(MAGIC + public_id.encode("ascii") + b"\0")
    created = False
    try:
        for i in range(0, len(wide), 2):
            require(33 <= wide[i] <= 126 and wide[i + 1] == 0, "Invalid desktop client registration.")
            payload.append(wide[i])
        with source.open("rb") as src, dest.open("xb") as out:
            created = True
            shutil.copyfileobj(src, out)
        h = begin(str(dest), False)
        require(h, "Cannot open the private copy for resource updating.")
        ok = False
        try:
            view = (c.c_ubyte * len(payload)).from_buffer(payload)
            ok = bool(update(h, RCDATA, RESOURCE, 0, view, len(payload)))
        finally:
            committed = end(h, not ok)
        require(ok and committed and matches_resource(dest, payload), "Private native resource was not committed.")
    except BaseException:
        if created:
            dest.unlink(missing_ok=True)
        raise
    finally:
        if payload:
            c.memset((c.c_ubyte * len(payload)).from_buffer(payload), 0, len(payload))


def from_store(source, dest, public_id):
    cred = c.POINTER(Credential)()
    require(read(SLOT, 1, 0, c.byref(cred)), "Required YouTube client registration is unavailable.")
    try:
        entry = cred.contents
        require(entry.kind == 1 and entry.user == public_id, "Stored registration does not match the native public client.")
        require(entry.blob and 0 < entry.size <= 1024, "Invalid desktop client registration.")
        wide = (c.c_ubyte * entry.size).from_address(c.addressof(entry.blob.contents))
        embed(source, dest, public_id, entry.user, wide)
    finally:
        free(cred)


def seven_zip():
    path = shutil.which("7z.exe") or (Path(os.environ["LOCALAPPDATA"]) / "DeloresStudio/tools/7z.exe")
    require(Path(path).is_file(), "Private NSIS verification needs the release 7-Zip 26.03 x64.")
    info = subprocess.check_output([path, "i"], encoding="utf-8", errors="replace")
    require(re.search(r"^7-Zip 26[.]03 [(]x64[)]", info, re.M), "Private NSIS verification needs the release 7-Zip 26.03 x64.")
    return path


@contextmanager
def installer_member(installer, seven):
    listing = subprocess.check_output([seven, "l", "-slt", "--", installer], encoding="utf-8", errors="replace")
    header, split, members = listing.partition("\n----------\n")
    require(split and "Type = Nsis" in header.splitlines() and
            sum(line.lower() == "path = reelwright.exe" for line in members.splitlines()) == 1,
            "Expected exactly one Reelwright host in the NSIS installer.")
    with subprocess.Popen([seven, "x", "-so", "-spd", "-y", "--", installer, "reelwright.exe"],
                          stdin=subprocess.DEVNULL, stdout=subprocess.PIPE) as proc:
        try:
            yield proc.stdout
        finally:
            proc.stdout.close()
        require(proc.wait() == 0, "Cannot read the native host from NSIS.")


def verify_installer(host, installer, seven, expected_hash):
    require(re.fullmatch(r"[a-fA-F0-9]{64}", expected_hash), "Missing verified host digest.")
    with host.open("rb") as f:
        require(hashlib.file_digest(f, "sha256").hexdigest() == expected_hash.lower(), "The verified private host changed during bundling.")
    with installer_member(installer, seven) as member:
        actual = hashlib.file_digest(member, "sha256").hexdigest()
    require(actual == expected_hash.lower(), "NSIS did not bundle the verified private host.")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=("prepare", "embed", "verify", "cleanup"))
    parser.add_argument("stage", type=Path)
    parser.add_argument("value", nargs="*")
    args = parser.parse_args()
    if args.action == "prepare":
        seven_zip()  # Check the verifier before accessing any credential.
    stage = private_stage(args.stage, create=args.action == "prepare")
    work = stage / ".bundle-work"
    release = work / "release"
    if args.action == "prepare":
        release.mkdir(parents=True)
        return
    for child in [work, release]:
        require(child.is_dir() and not child.lstat().st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT,
                "Invalid private bundle directory.")
    if args.action == "cleanup":
        # Both the stage and this fixed child have been checked above. On Windows,
        # Python 3.8+ also unlinks junctions without recursing into their targets.
        shutil.rmtree(work)
    elif args.action == "embed":
        public_installer, public_id = args.value
        # Tauri stamps the bundle kind into the host. Bind the credential only after
        # getting the actual NSIS-stamped executable, independently of Cargo caches.
        source = work / "public-nsis-host.exe"
        with installer_member(Path(public_installer), seven_zip()) as member, source.open("xb") as dest:
            shutil.copyfileobj(member, dest)
        from_store(source, release / "reelwright.exe", public_id)
    else:
        version, digest = args.value
        require(re.fullmatch(r"[A-Za-z0-9.+-]+", version), "Invalid build version.")
        verify_installer(release / "reelwright.exe", release / "bundle/nsis" / f"Reelwright_{version}_x64-setup.exe", seven_zip(), digest)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, struct.error, subprocess.SubprocessError) as exc:
        # Diagnostics from credential validation use fixed text. A process never receives secret arguments.
        print(f"Private native release failed: {exc}", file=sys.stderr)
        sys.exit(1)
