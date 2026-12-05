#!/usr/bin/env bash
# Tests for check-llama-cmake.sh on made-up target folders. No build, no network.
# Usage: bash scripts/ci/test-check-llama-cmake.sh
set -u

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$here/check-llama-cmake.sh"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

failures=0

check() {
  # check <name> <condition result: 0 = ok>
  if [ "$2" -eq 0 ]; then
    echo "ok   $1"
  else
    echo "FAIL $1"
    failures=$((failures + 1))
  fi
}

# cache <target-dir> <hash> <lines...>: writes one CMakeCache.txt
cache() {
  local dir="$1/release/build/llama-cpp-sys-2-$2/out/build"
  shift 2
  mkdir -p "$dir"
  printf '%s\n' '# This is the CMakeCache file.' "$@" > "$dir/CMakeCache.txt"
}

good=(LLAMA_SUBPROCESS:BOOL=OFF MTMD_VIDEO:BOOL=OFF 'LLAMA_OPENSSL:BOOL=ON')

passes_on_a_good_build() {
  cache "$work/good" 1 "${good[@]}"
  bash "$script" "$work/good" >/dev/null
}

passes_on_two_good_builds() {
  cache "$work/two" 1 "${good[@]}"
  cache "$work/two" 2 "${good[@]}"
  bash "$script" "$work/two" | grep -q '^2 llama.cpp build(s) checked$'
}

fails_with_subprocess_on() {
  cache "$work/sub" 1 LLAMA_SUBPROCESS:BOOL=ON MTMD_VIDEO:BOOL=OFF
  ! bash "$script" "$work/sub" >/dev/null
}

fails_with_video_on() {
  cache "$work/video" 1 LLAMA_SUBPROCESS:BOOL=OFF MTMD_VIDEO:BOOL=ON
  ! bash "$script" "$work/video" >/dev/null
}

fails_when_one_of_two_is_bad() {
  cache "$work/mixed" 1 "${good[@]}"
  cache "$work/mixed" 2 LLAMA_SUBPROCESS:BOOL=ON MTMD_VIDEO:BOOL=OFF
  ! bash "$script" "$work/mixed" >/dev/null
}

fails_with_openssl_found() {
  cache "$work/ssl" 1 "${good[@]}" 'OPENSSL_SSL_LIBRARY:FILEPATH=/usr/lib/libssl.so'
  ! bash "$script" "$work/ssl" >/dev/null
}

fails_without_a_build() {
  mkdir -p "$work/empty"
  ! bash "$script" "$work/empty" >/dev/null
}

fails_on_a_missing_folder() {
  ! bash "$script" "$work/missing" >/dev/null
}

usage_error_on_two_arguments() {
  bash "$script" a b >/dev/null 2>&1
  [ "$?" -eq 2 ]
}

for t in passes_on_a_good_build passes_on_two_good_builds fails_with_subprocess_on \
  fails_with_video_on fails_when_one_of_two_is_bad fails_with_openssl_found \
  fails_without_a_build fails_on_a_missing_folder usage_error_on_two_arguments; do
  "$t"
  check "$t" $?
done

if [ "$failures" -ne 0 ]; then
  echo "$failures test(s) failed"
  exit 1
fi
echo "all tests passed"
