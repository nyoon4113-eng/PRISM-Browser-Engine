#!/usr/bin/env bash
# Fetches the parts of the Web Platform Tests that CI runs, at a pinned
# commit, so a score changes only when PRISM does. To move to a newer
# commit, change WPT_COMMIT and raise or lower bench/baseline.txt to match
# in the same pull request.
#
#   bash .github/fetch-wpt.sh <folder>
set -euo pipefail
WPT_COMMIT=39d15e612e8091601fffd5fb843487baf1a19d55
dir=$1
git init -q "$dir"
git -C "$dir" remote add origin https://github.com/web-platform-tests/wpt
git -C "$dir" sparse-checkout set --no-cone 'css/*/parsing/*' 'css/support/*' \
  'css/CSS2/normal-flow/*' 'css/css-align/*' 'css/css-flexbox/*' 'css/css-grid/*' \
  'css/css-position/*' 'css/css-sizing/*' 'css/css-tables/*' \
  'html/syntax/parsing/resources/*' 'images/*'
git -C "$dir" fetch -q --depth 1 --filter=blob:none origin "$WPT_COMMIT"
git -C "$dir" checkout -q FETCH_HEAD
