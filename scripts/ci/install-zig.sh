#!/usr/bin/env bash
# Installs zig and cargo-zigbuild for the musl builds of rezzer with vision: llama.cpp is
# C++, and zig brings musl and libc++ and links them statically. A virtual environment under
# RUNNER_TEMP holds both, pinned by version and hash (scripts/ci/zig-requirements.txt); its
# bin folder goes on GITHUB_PATH, so later steps find cargo-zigbuild and the python3 that
# runs `python3 -m ziglang`.
#
# Usage: scripts/ci/install-zig.sh (in a GitHub Actions job on Linux)
set -euo pipefail

: "${RUNNER_TEMP:?RUNNER_TEMP is not set}"
: "${GITHUB_PATH:?GITHUB_PATH is not set}"

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
venv="$RUNNER_TEMP/zig-venv"

python3 -m venv "$venv"
"$here"/retry.sh 5 "$venv/bin/python3" -m pip install --disable-pip-version-check \
  --require-hashes --only-binary :all: -r "$here/zig-requirements.txt"

echo "$venv/bin" >> "$GITHUB_PATH"
"$venv/bin/python3" -m ziglang version
"$venv/bin/cargo-zigbuild" --version
