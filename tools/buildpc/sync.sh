#!/usr/bin/env bash
# Copy one branch of this repo to the build PC (a helper with the cores and memory for full builds)
# and check it out in its own worktree there. The build PC needs no GitHub credentials: the branch
# travels as a git bundle over ssh.
#
#   RW_BUILD_HOST=<ssh host> RW_BUILD_ROOT='C:\Users\<you>\rw' tools/buildpc/sync.sh <branch> [<owner>]
#
# RW_BUILD_HOST: the build PC's name in your ssh config. RW_BUILD_ROOT: the folder on it that holds
# the checkouts, written as Windows writes it. Both are required.
# <owner> (default: claude) keeps Claude's and Codex's checkouts and build folders apart:
#   repo:      <root>\repo           (bare; keeps each tip as refs/laptop/<owner>/<branch>)
#   worktree:  <root>\<owner>\<branch with / replaced by ->  (detached checkout of the tip)
#   target:    <root>\target-<owner> (set CARGO_TARGET_DIR to it)
# Build there with, for example:
#   ssh <host> "cd /d <root>\claude\main && set "PATH=%USERPROFILE%\.cargo\bin;%PATH%" && set "CARGO_TARGET_DIR=<root>\target-claude" && cargo test --locked -p rw-studio"
# Always write cmd's set as set "NAME=value": plain `set NAME=value && ...` keeps the space before && in the value.
# The build PC needs no build guard: it has the memory. Never touch the other owner's worktree or target.
set -euo pipefail
host="${RW_BUILD_HOST:-}"
root="${RW_BUILD_ROOT:-}"
[ -n "$host" ] || { echo "RW_BUILD_HOST is not set. Set it to the build PC's name in your ssh config and run again." >&2; exit 2; }
[ -n "$root" ] || { echo "RW_BUILD_ROOT is not set. Set it to the folder on the build PC that holds the checkouts (for example C:\Users\<you>\rw) and run again." >&2; exit 2; }
root="$(printf '%s' "$root" | sed 's/[\\/]*$//')"
root_fwd="$(printf '%s' "$root" | tr '\\' '/')"
branch="${1:?usage: sync.sh <branch> [owner]}"
owner="${2:-claude}"
case "$owner" in claude|codex) ;; *) echo "owner must be claude or codex" >&2; exit 2 ;; esac
repo_root="$(git rev-parse --show-toplevel)"
git -C "$repo_root" rev-parse --verify --quiet "refs/heads/$branch" >/dev/null || { echo "no local branch $branch" >&2; exit 2; }
safe="${branch//\//-}"
tip="$(git -C "$repo_root" rev-parse "refs/heads/$branch")"
bundle="$(mktemp -d)/rw-$safe.bundle"
git -C "$repo_root" bundle create "$bundle" "refs/heads/$branch" >/dev/null 2>&1
SSH=C:/Windows/System32/OpenSSH/ssh.exe
SCP=C:/Windows/System32/OpenSSH/scp.exe
"$SSH" "$host" "if not exist $root\\bundles md $root\\bundles" >/dev/null
"$SCP" -q "$bundle" "$host:$root_fwd/bundles/rw-$safe.bundle"
rm -f "$bundle"
wt="$root\\$owner\\$safe"
ref="refs/laptop/$owner/$safe"
"$SSH" "$host" "cd /d $root && (if not exist repo git init -q --bare repo) && git -C repo fetch -q --force $root\\bundles\\rw-$safe.bundle refs/heads/$branch:$ref && (if not exist $wt (git -C repo worktree add -q --force --detach $wt $tip) else (git -C $wt checkout -q --force --detach $tip && git -C $wt clean -qfd -e node_modules -e app/stage)) && git -C $wt log --oneline -1"
echo "$host: $wt at $tip"
