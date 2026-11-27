"""Approximation of the Marketplace's Gitleaks `generic-api-key` rule, for local pre-checks.

The Marketplace runs Gitleaks 8.30.1 with its default rules, no waivers and no ignore files.
That rule fires on an identifier containing access/auth/api/credential/creds/key/password/
secret/token that is assigned a 10+ character string with enough entropy. Rename such
constants *_STORAGE_NAME, *_ENTRY or *_PREF. This is a dev tool; it is not a replacement
for the pinned Gitleaks run in `rw-release dry-run`. Run it with python -I.

usage: python -I secret_scan.py REPO [--tree HEAD|worktree]
Exit 0 = no findings, 1 = findings (printed with the secret redacted), 2 = error.
"""
import math
import re
import subprocess
import sys
from pathlib import Path

RULE = re.compile(
    r"""(?i)[\w.-]{0,50}?(?:access|auth|(?-i:[Aa]pi|API)|credential|creds|key|passw(?:or)?d|secret|token)"""
    r"""(?:[ \t\w.-]{0,20})[\s'"]{0,3}(?:=|>|:{1,3}=|\|\||:|=>|\?=|,)[\x60'"\s=]{0,5}"""
    r"""([\w.=-]{10,150}|[a-z0-9][a-z0-9+/]{11,}={0,3})(?:[\x60'"\s;]|\[nr]|$)"""
)
KEYWORDS = ("access", "api", "auth", "key", "credential", "creds", "passw", "secret", "token")
SKIP_PATH = re.compile(
    r"(\.(jpe?g|gif|png|webp|ico|pdf|docx?|bin|svg|socket|woff2?|ttf|mp[34]|wav|mov|exe|dll|safetensors|zip|gz)$)"
    r"|(^|/)(package-lock\.json|Cargo\.lock|yarn\.lock|pnpm-lock\.yaml|go\.sum)$"
)


def entropy(s: str) -> float:
    return -sum(s.count(c) / len(s) * math.log2(s.count(c) / len(s)) for c in set(s))


def scan_text(text: str):
    for number, line in enumerate(text.splitlines(), 1):
        low = line.lower()
        if len(line) > 4000 or not any(k in low for k in KEYWORDS):
            continue
        for m in RULE.finditer(line):
            secret = m.group(1)
            if re.fullmatch(r"[a-zA-Z_.-]+", secret):
                continue  # gitleaks' generic allowlist: letters only
            if not any(c.isdigit() for c in secret):
                continue
            if entropy(secret) < 3.5:
                continue
            yield number, m.group(0).replace(secret, "<redacted>")[:140]


def main() -> int:
    repo = Path(sys.argv[1]).resolve()
    tree = sys.argv[sys.argv.index("--tree") + 1] if "--tree" in sys.argv else "worktree"
    if tree == "HEAD":
        names = subprocess.check_output(["git", "ls-tree", "-rz", "--name-only", "HEAD"], cwd=repo).decode().split("\0")
    else:
        names = subprocess.check_output(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=repo).decode().split("\0")
    findings = 0
    files = 0
    for name in filter(None, names):
        if SKIP_PATH.search(name):
            continue
        try:
            if tree == "HEAD":
                data = subprocess.check_output(["git", "show", f"HEAD:{name}"], cwd=repo)
            else:
                data = (repo / name).read_bytes()
        except (OSError, subprocess.CalledProcessError):
            continue
        if b"\0" in data[:8192]:
            continue
        files += 1
        for number, shown in scan_text(data.decode("utf-8", "replace")):
            findings += 1
            print(f"{name}:{number}: {shown}")
    print(f"scanned {files} text files from {tree}; {findings} finding(s)")
    return 1 if findings else 0


if __name__ == "__main__":
    sys.exit(main())
