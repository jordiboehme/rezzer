#!/usr/bin/env bash
# Runs the tests that load the real vision model: pagevision's model tests and the whole
# pipeline in crates/rezzer-vision/tests/real.rs. They are built only with the model-tests
# feature, which no CI job and no workspace run turns on. Nothing is downloaded: the model
# files must already be in the folder that PAGEVISION_MODEL_DIR names (for example the folder
# `rezzer model path` prints after `rezzer model pull`). The tests never write to it.
# Each test loads the model (about 3.6 GB); .config/nextest.toml runs them one at a time.
# Extra arguments go to cargo nextest, for example a test name filter.
# Usage: PAGEVISION_MODEL_DIR=<folder> scripts/vision-model-tests.sh [nextest arguments]
set -eu

if [ -z "${PAGEVISION_MODEL_DIR:-}" ]; then
    echo "PAGEVISION_MODEL_DIR is not set. Set it to the folder with the four model files." >&2
    exit 2
fi
if [ ! -d "$PAGEVISION_MODEL_DIR" ]; then
    echo "PAGEVISION_MODEL_DIR is not a folder: $PAGEVISION_MODEL_DIR" >&2
    exit 2
fi

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
exec cargo nextest run -p pagevision -p rezzer-vision \
    --features pagevision/model-tests,rezzer-vision/model-tests "$@"
