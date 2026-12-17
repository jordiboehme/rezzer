#!/bin/bash
# The reads of a scored folder checked again, with the scorecard tool of another commit and,
# when given, another truth.
# usage: rescore.sh <tool-commit> <scored-dir> <out-dir> [truth-dir]
#
# <scored-dir> is a folder scorecard.sh wrote: its reads in dump/<set>/ and its truth in
# truth/<set>/. The scorecard tool of <tool-commit> is built in the worktree
# $MEASURE_HOME/tool (build output in $MEASURE_HOME/tool-target) and checks every set of
# dump/ against the truth of <scored-dir>, or against [truth-dir] laid out as <scored-dir>/truth.
# It writes in <out-dir>:
#   scorecard-<tool-commit>.tsv, regions-<tool-commit>.tsv, scorecard-<tool-commit>.md
#   check-<set>.txt     per file and class, with the failing facts
#   truth/<set>/        a copy of the truth used, so that scorecard bar can read it
#   rescore.txt         the tool commit and the truth folder used
# The tables of an earlier rescore in <out-dir> are removed first: it holds one table.
# No PDF is read: the reads stay as they are. So two folders rescored with one tool and one
# truth differ only by their reads (scorecard bar compares them).
# See common.sh for the environment.
set -u
. "$(dirname "$0")/common.sh"
[ $# -ge 3 ] && [ $# -le 4 ] || {
  echo "usage: rescore.sh <tool-commit> <scored-dir> <out-dir> [truth-dir]" >&2
  exit 2
}
C=$(git -C "$REPO" rev-parse --short=8 "$1^{commit}") || exit 2
SCORED=$(cd "$2" && pwd) || exit 2
[ -d "$SCORED/dump" ] || { echo "no reads in $SCORED/dump" >&2; exit 2; }
TRUTH=$(cd "${4:-$SCORED/truth}" && pwd) || exit 2
mkdir -p "$3" || exit 2
OUT=$(cd "$3" && pwd)
[ "$OUT" = "$SCORED" ] && { echo "the out-dir is the scored folder" >&2; exit 2; }
case $TRUTH/ in
  "$OUT"/*) echo "the truth $TRUTH is inside the out-dir" >&2; exit 2 ;;
esac

LINE="rescore: tool $C, truth $TRUTH, reads $SCORED/dump"
echo "$LINE"
echo "$LINE" > "$OUT/rescore.txt"

# The first line of the output is the one above: git writes nothing to stdout here.
WT=$MEASURE_HOME/tool
worktree "$1" >&2
waitlock
(cd "$WT" && CARGO_TARGET_DIR="$MEASURE_HOME/tool-target" cargo build --release -p scorecard) \
  > "$OUT/build.log" 2>&1 || { echo "the tool of $C is not built, see $OUT/build.log" >&2; exit 1; }
SC=$MEASURE_HOME/tool-target/release/scorecard

TSV=$OUT/scorecard-$C.tsv
REGIONS=$OUT/regions-$C.tsv
rm -f "$OUT"/scorecard-*.tsv "$OUT"/regions-*.tsv "$OUT"/scorecard-*.md "$OUT"/check-*.txt
rm -rf "$OUT/truth"
mkdir -p "$OUT/truth"
SETS=$(cd "$SCORED/dump" && find . -mindepth 1 -maxdepth 1 -type d | sed 's|^\./||' | LC_ALL=C sort)
[ -n "$SETS" ] || { echo "no set in $SCORED/dump" >&2; exit 2; }
for set in $SETS; do
  [ -d "$TRUTH/$set" ] || { echo "no truth for the set $set in $TRUTH" >&2; exit 1; }
  "$SC" check --names --set "$set" --tsv "$TSV" --regions-tsv "$REGIONS" \
    "$TRUTH/$set" "$SCORED/dump/$set" > "$OUT/check-$set.txt" \
    || { echo "the check of $set failed" >&2; exit 1; }
  mkdir -p "$OUT/truth/$set"
  cp -R "$TRUTH/$set/." "$OUT/truth/$set" || exit 1
done
"$SC" summary "$C" "$TSV" "$REGIONS" > "$OUT/scorecard-$C.md" || exit 1
echo "written: $TSV, $REGIONS, $OUT/scorecard-$C.md"
UNREAD=$(awk -F'\t' 'NR > 1 && $3 == "table" { n += $6 } END { print n + 0 }' "$TSV")
if [ "$UNREAD" -ne 0 ]; then
  echo "$UNREAD assertion files have no read: their facts are in no count" >&2
  exit 4
fi
