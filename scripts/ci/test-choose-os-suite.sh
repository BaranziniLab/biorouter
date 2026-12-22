#!/usr/bin/env bash
# Each choice choose-os-suite.sh makes, replayed in a throwaway repository.
set -euo pipefail
cd "$(dirname "$0")/../.."
chooser=$PWD/scripts/ci/choose-os-suite.sh
workflow=$PWD/.github/workflows/rust.yml
repo=$(mktemp -d)
trap 'rm -rf "$repo"' EXIT
cd "$repo"
unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE CHOOSE_SUITE_BASE CHOOSE_SUITE_HEAD
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.org GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.org
export CI_FULL_SUITE=false
git init -q

extension=crates/biorouter/src/agents/code_execution_extension
bounded=crates/biorouter-sandbox/src/bounded_fs
mkdir -p "$extension/transfer" "$bounded" crates/biorouter-sandbox/tests crates/biorouter/src/session docs .cargo

# manifest <workspace version> <serde version>
manifest() {
  cat > Cargo.toml <<TOML
[workspace]
members = ["crates/*"]

[workspace.package]
edition = "2021"
version = "$1"

[workspace.dependencies]
serde = { version = "$2" }
TOML
}
# lock <own version> <version of a registry crate that shares our number> <serde version>
lock() {
  cat > Cargo.lock <<TOML
version = 4

[[package]]
name = "biorouter"
version = "$1"
dependencies = [
 "same-number",
 "serde",
]

[[package]]
name = "biorouter-sandbox"
version = "$1"

[[package]]
name = "same-number"
version = "$2"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "00"

[[package]]
name = "serde"
version = "$3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "11"
TOML
}

manifest 1.2.0 1.0.0
lock 1.2.0 1.2.0 1.0.0
printf '[toolchain]\nchannel = "1.92"\n' > rust-toolchain.toml
printf '[env]\nA = "1"\n' > .cargo/config.toml
echo 'version.workspace = true' > crates/biorouter/Cargo.toml
for file in "$extension.rs" "$extension/wait.rs" "$extension/transfer/sink.rs" "$bounded/mod.rs" \
  crates/biorouter-sandbox/tests/bounded_fs.rs crates/biorouter/src/session/store.rs; do
  echo '// one' > "$file"
done
echo one > docs/page.md
git add -A
git commit -qm base
base=$(git rev-parse HEAD)

failed=0
# expect <case> <os> <outputs, joined by spaces>. Commits the tree as it
# stands, asks the chooser, then returns the tree to the base commit.
expect() {
  git add -A
  git commit -qm "$1"
  answer "$1" "$2" "$3"
  git reset -q --hard "$base"
}
answer() {
  local got=status
  : > output
  GITHUB_OUTPUT=output "$chooser" "$2" > log 2>&1 && got=$(paste -sd' ' output)
  if [ "$got" != "$3" ]; then
    echo "$1 ($2): expected '$3', got '$got'" >&2
    sed 's/^/    /' log >&2
    failed=1
  fi
  rm -f output log
}

# A release's version bump moves no dependency.
manifest 1.3.0 1.0.0; lock 1.3.0 1.2.0 1.0.0
expect 'a pure version bump' windows 'full=false transfer=false'
manifest 1.3.0 1.0.0; lock 1.3.0 1.2.0 1.0.0; echo '// two' > crates/biorouter/src/session/store.rs
expect 'a version bump beside ordinary code' windows 'full=false transfer=false'
manifest 1.3.0 1.0.0; lock 1.3.0 1.2.0 1.0.1
expect 'a version bump and one locked dependency' windows 'full=true transfer=true'
manifest 1.3.0 1.0.1; lock 1.3.0 1.2.0 1.0.0
expect 'a version bump and one manifest dependency' windows 'full=true transfer=true'
manifest 1.3.0 1.0.0; lock 1.3.0 1.3.0 1.0.0
expect 'a registry crate that moves with our version' windows 'full=true transfer=true'
manifest 1.3.0 1.0.0; lock 1.3.0 1.2.0 1.0.0; echo 'serde = "1"' >> crates/biorouter/Cargo.toml
expect "a version bump and a crate's own manifest" windows 'full=true transfer=true'
lock 1.3.0 1.2.0 1.0.0
expect 'a lockfile that disagrees with the manifest' windows 'full=true transfer=true'
git rm -q Cargo.lock
expect 'a deleted lockfile' windows 'full=true transfer=true'
echo 'channel = "1.93"' >> rust-toolchain.toml
expect 'the toolchain' windows 'full=true transfer=true'
echo 'B = "2"' >> .cargo/config.toml
expect 'the Cargo configuration' windows 'full=true transfer=true'

# The transfer test follows its own code, the sandbox and its bounded files.
echo '// two' > "$extension/transfer/sink.rs"
expect 'the transfer sink' windows 'full=false transfer=true'
echo '// two' > "$extension.rs"
expect "the extension's own module" windows 'full=false transfer=true'
echo '// two' > "$bounded/mod.rs"
expect 'the bounded file code' windows 'full=false transfer=true'
echo '// two' > crates/biorouter-sandbox/tests/bounded_fs.rs
expect "the sandbox's integration tests" windows 'full=false transfer=true'
git mv "$extension/wait.rs" crates/biorouter/src/session/wait.rs
expect 'a file moved out of the extension' windows 'full=false transfer=true'
echo two > docs/page.md
expect 'a document' windows 'full=false transfer=false'
echo '#[cfg(windows)]' > crates/biorouter/src/session/store.rs
expect 'a Windows cfg' windows 'full=true transfer=true'
echo '// two' > "$extension/transfer/sink.rs"
expect 'the transfer sink, on a Mac' macos 'full=false'

# What cannot be read takes the full suite.
answer 'no base commit' windows 'full=true transfer=true'
answer 'no base commit' macos 'full=true'
CI_FULL_SUITE=true answer 'a push to main, a nightly or ci:full' windows 'full=true transfer=true'
manifest 1.3.0 1.0.0; lock 1.3.0 1.2.0 1.0.0
git add -A
git commit -qm 'a bump whose base cannot be read'
object=$(git rev-parse HEAD^1:Cargo.lock)
rm -f ".git/objects/${object:0:2}/${object:2}"
answer 'a version bump whose base lockfile is missing' windows 'full=true transfer=true'

# The workflow has to read the answer, and run the test when there is none.
step=$(grep -A1 -F 'name: Transfer coordinator publication on Windows' "$workflow") || step=
if [[ "$step" != *"if: steps.suite.outputs.full != 'true' && steps.suite.outputs.transfer != 'false'" ]]; then
  echo "rust.yml's transfer step does not follow this script's answer: $step" >&2
  failed=1
fi

[ "$failed" = 0 ] && echo 'the OS suite chooser makes every expected choice'
exit "$failed"
