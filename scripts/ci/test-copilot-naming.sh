#!/usr/bin/env bash
# One batch should behave like independent files even at malformed Rust boundaries.
set -euo pipefail
cd "$(dirname "$0")/../.."
repo=$(mktemp -d)
trap 'rm -rf "$repo"' EXIT
mkdir -p "$repo/scripts"
cp scripts/check-computer-use-naming.sh "$repo/scripts/"
cd "$repo"
unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
git init -q

cap=ui/desktop/src/components/settings/capabilities
mkdir -p "$cap" crates/demo/src/nested/tests crates/demo/tests crates/biorouter/src/prompts bin
printf "%s\n" "key: 'computercontroller'" "label: 'Biorouter Copilot'" > "$cap/capabilities.ts"
echo 'formerly Computer Use' > biorouter-self-test.yaml
echo 'Computer Use' > ui/desktop/src/input.test.tsx
echo 'Computer Controller' > crates/demo/tests/ignored.rs
echo 'BioRouter Copilot' > "crates/demo/src/nested/tests/a b.rs"
echo 'computercontroller' > "crates/biorouter/src/prompts/test [x].md"
echo 'agent-desktop' > "ui/desktop/src/reader's.tsx"
printf '#[cfg(test)]\nmod unfinished {\nComputer Use\n' > crates/demo/src/a.rs
printf 'Computer Controller\n#[cfg(test)] // Open Computer Use' > crates/demo/src/b.rs
cat > crates/demo/src/c.rs <<'RUST'
mod live {
Codex Copilot
}
#[cfg(all(test, unix))]
pub mod nested
{
fn bad() { "Computer Use"; }
}
#[cfg(test)]
use helper;
Computer Use
BioRouter Copilot
RUST
touch crates/demo/src/deleted.rs crates/demo/src/empty.rs
git add -f crates ui biorouter-self-test.yaml
rm crates/demo/src/deleted.rs

export REAL_AWK
REAL_AWK=$(command -v awk)
printf '%s\n' '#!/bin/sh' 'printf . >> calls' 'exec "$REAL_AWK" "$@"' > bin/awk
chmod +x bin/awk
status=0
PATH="$PWD/bin:$PATH" bash scripts/check-computer-use-naming.sh 2> report || status=$?
[[ $status == 1 ]] || { cat report >&2; exit 1; }
grep -E '^(crates/|ui/|biorouter-self-test.yaml:)' report > matches
diff -u - matches <<'EXPECTED'
crates/demo/src/b.rs:1:Computer Controller
crates/demo/src/c.rs:2:Codex Copilot
crates/demo/src/b.rs:2:#[cfg(test)] // Open Computer Use
crates/demo/src/c.rs:11:Computer Use
crates/demo/src/c.rs:12:BioRouter Copilot
crates/demo/src/nested/tests/a b.rs:1:BioRouter Copilot
crates/biorouter/src/prompts/test [x].md:1:computercontroller
ui/desktop/src/reader's.tsx:1:agent-desktop
EXPECTED
[[ $(cat calls) == . ]] || { echo "Expected one awk batch for the fixture." >&2; exit 1; }
