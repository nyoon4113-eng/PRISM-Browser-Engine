#!/usr/bin/env bash
# Counts the CPU instructions of each Tier 1 stage with callgrind, one run
# per stage, collecting only inside that stage's function.
#
#   bench/tier1/count.sh <prism-tier1 binary> <page.html>
#
# Prints `instr.<stage> <count>` lines, and adds them to the file
# PRISM_SCORES names, if set.
set -euo pipefail
bin=$1
page=$2
out=$(mktemp -d)
for stage in html style layout text list tiles; do
  valgrind --tool=callgrind --callgrind-out-file="$out/$stage" --collect-atstart=no \
    "--toggle-collect=*stage_${stage}*" "$bin" "$page" --once 2> "$out/$stage.log"
  count=$(awk '/^summary:/ { print $2 }' "$out/$stage")
  if [ -z "$count" ] || [ "$count" = 0 ]; then
    echo "callgrind counted nothing for stage $stage" >&2
    cat "$out/$stage.log" >&2
    exit 1
  fi
  echo "instr.$stage $count"
  if [ -n "${PRISM_SCORES:-}" ]; then
    echo "instr.$stage $count" >> "$PRISM_SCORES"
  fi
done
rm -rf "$out"
