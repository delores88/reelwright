#!/usr/bin/env bash
# Copy one branch of this repo to AntonPC (32 cores, 256 GB) and check it out in its own worktree there.
# AntonPC has no GitHub credentials, so the branch travels as a git bundle over the home network.
#
#   tools/anton/sync.sh <branch> [<owner>]
#
# <owner> (default: claude) keeps Claude's and Codex's checkouts and build folders apart:
#   repo:      C:\Users\benny\rw\repo           (bare; keeps each tip as refs/laptop/<owner>/<branch>)
#   worktree:  C:\Users\benny\rw\<owner>\<branch with / replaced by ->  (detached checkout of the tip)
#   target:    C:\Users\benny\rw\target-<owner> (set CARGO_TARGET_DIR to it)
# Build there with, for example:
#   ssh antonpc "cd /d C:\Users\benny\rw\claude\main && set "PATH=%USERPROFILE%\.cargo\bin;%PATH%" && set "CARGO_TARGET_DIR=C:\Users\benny\rw\target-claude" && cargo test --locked -p rw-studio"
# Always write cmd's set as set "NAME=value": plain `set NAME=value && ...` keeps the space before && in the value.
# AntonPC needs no build guard: it has the memory. Never touch the other owner's worktree or target.
set -euo pipefail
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
"$SSH" antonpc "if not exist C:\\Users\\benny\\rw\\bundles md C:\\Users\\benny\\rw\\bundles" >/dev/null
"$SCP" -q "$bundle" "antonpc:C:/Users/benny/rw/bundles/rw-$safe.bundle"
rm -f "$bundle"
wt="C:\\Users\\benny\\rw\\$owner\\$safe"
ref="refs/laptop/$owner/$safe"
"$SSH" antonpc "cd /d C:\\Users\\benny\\rw && (if not exist repo git init -q --bare repo) && git -C repo fetch -q --force C:\\Users\\benny\\rw\\bundles\\rw-$safe.bundle refs/heads/$branch:$ref && (if not exist $wt (git -C repo worktree add -q --force --detach $wt $tip) else (git -C $wt checkout -q --force --detach $tip && git -C $wt clean -qfd -e node_modules -e app/stage)) && git -C $wt log --oneline -1"
echo "AntonPC: $wt at $tip"
