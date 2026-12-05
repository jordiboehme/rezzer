#!/usr/bin/env bash
# Checks that every llama.cpp build in a cargo target folder was configured as
# .cargo/config.toml and cmake/llama-no-subprocess.cmake ask (AGENTS.md: no external
# processes): LLAMA_SUBPROCESS and MTMD_VIDEO off, and no OpenSSL library found.
# llama-cpp-sys-2's build script does not rerun when these settings change, so an
# old build from a cache could still have them on; this check catches that.
#
# Usage: scripts/ci/check-llama-cmake.sh [<target-dir>]   (default: target)
# Exit 0 when at least one CMakeCache.txt is found and all pass, 1 otherwise,
# 2 on bad usage.
set -euo pipefail

if [ "$#" -gt 1 ]; then
  echo "usage: $(basename "$0") [<target-dir>]" >&2
  exit 2
fi
dir="${1:-target}"
if [ ! -d "$dir" ]; then
  echo "::error::$dir is not a folder"
  exit 1
fi

found=0
bad=0
while IFS= read -r -d '' cache; do
  found=$((found + 1))
  echo "checking $cache"
  for want in 'LLAMA_SUBPROCESS:BOOL=OFF' 'MTMD_VIDEO:BOOL=OFF'; do
    if ! grep -qxF -- "$want" "$cache"; then
      echo "::error file=$cache::$cache lacks $want"
      bad=1
    fi
  done
  if grep -q '^OPENSSL_SSL_LIBRARY:FILEPATH=/' "$cache"; then
    echo "::error file=$cache::$cache found an OpenSSL library"
    bad=1
  fi
done < <(find "$dir" -path '*/build/llama-cpp-sys-2-*/out/build/CMakeCache.txt' -type f -print0)

if [ "$found" -eq 0 ]; then
  echo "::error::no llama-cpp-sys-2 CMakeCache.txt under $dir"
  exit 1
fi
echo "$found llama.cpp build(s) checked"
exit "$bad"
