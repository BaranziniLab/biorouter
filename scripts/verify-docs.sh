#!/usr/bin/env bash
# Checks of the docs/ tree that need no judgement. All must pass (exit 0).
# scripts/docs-lint.py holds the rules about the text of each document.
set -euo pipefail
REPO="$(cd "$(dirname "$0")/.." && pwd)"
DOCS="$REPO/docs"
FAIL=0

check() {
  local desc="$1"; local cmd="$2"; local expect_empty="${3:-true}"
  echo -n "  CHECK: $desc ... "
  local result
  result=$(eval "$cmd" 2>/dev/null || true)
  if [ "$expect_empty" = "true" ] && [ -z "$result" ]; then
    echo "PASS"
  elif [ "$expect_empty" = "false" ] && [ -n "$result" ]; then
    echo "PASS"
  else
    echo "FAIL"
    [ -n "$result" ] && echo "    -> $result" | head -5
    FAIL=1
  fi
}

echo "=== Biorouter Docs Verification ==="

# A page stays HTML when it renders something Markdown cannot, and the index of its folder
# names it (docs/organization.md, sections 6 and 7). docs/website/ is the source of the
# public site.
unnamed_html() {
  local page
  find "$DOCS" -name '*.html' -not -path "$DOCS/website/*" | while IFS= read -r page; do
    grep -qF "$(basename "$page")" "$(dirname "$page")/README.md" 2>/dev/null || echo "$page"
  done
}
check "every .html page outside docs/website/ is named in its folder's README.md" unnamed_html

check "no .mp4/.mp3 files in docs/" \
  "find '$DOCS' \( -name '*.mp4' -o -name '*.mp3' \) 2>/dev/null"

# The tripwire lives in its own script so the Justfile and this file read one definition.
# It writes only on failure, so the check passes on an empty result.
check "no retired-upstream or publisher names in tracked files or file names (NOTICE excepted)" \
  "'$REPO/scripts/check-no-goose-block.sh' 2>&1 >/dev/null | head -5"

# The word itself is fine (a style recipe); what a reader could type or open is not.
check "no command, flag, file or folder still says recipe where it is now workflow (records excepted)" \
  "grep -rnE 'biorouter recipe|--recipe|\brecipes?\.(ya?ml|json)|/recipes?/' '$DOCS' --include='*.md' \
   | grep -v '^$DOCS/history/'"

check "docs/docs/ directory does not exist" \
  "[ -d '$DOCS/docs' ] && echo 'exists' || echo ''" \
  "true"

check "documentation/ directory does not exist" \
  "[ -d '$REPO/documentation' ] && echo 'exists' || echo ''" \
  "true"

echo ""
if [ "$FAIL" -eq 0 ]; then
  echo "ALL CHECKS PASSED"
  exit 0
else
  echo "SOME CHECKS FAILED"
  exit 1
fi
