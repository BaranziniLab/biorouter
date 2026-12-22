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

mkdir -p crates/biorouter-sandbox/src/windows crates/biorouter-sandbox/tests \
  crates/biorouter/src/session docs .cargo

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
for file in crates/biorouter-sandbox/src/windows/acl.rs crates/biorouter-sandbox/tests/bounded_fs.rs \
  crates/biorouter/src/session/store.rs; do
  echo '// one' > "$file"
done
echo one > docs/page.md
git add -A
git commit -qm base
base=$(git rev-parse HEAD)

failed=0
# expect <case> <os> <output>. Commits the tree as it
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

# Any change to Cargo.lock or a Cargo.toml takes the full Windows suite. A
# release's version bump is no exception: it is the change that ships, and the
# subset leaves out most of what Windows alone runs.
manifest 1.3.0 1.0.0; lock 1.3.0 1.2.0 1.0.0
expect 'a pure version bump' windows 'full=true'
manifest 1.3.0 1.0.0; lock 1.3.0 1.2.0 1.0.0
expect 'a pure version bump, on a Mac' macos 'full=false'
manifest 1.3.0 1.0.0; lock 1.3.0 1.2.0 1.0.0; echo '// two' > crates/biorouter/src/session/store.rs
expect 'a version bump beside ordinary code' windows 'full=true'
manifest 1.3.0 1.0.0; lock 1.3.0 1.2.0 1.0.1
expect 'a version bump and one locked dependency' windows 'full=true'
manifest 1.3.0 1.0.1; lock 1.3.0 1.2.0 1.0.0
expect 'a version bump and one manifest dependency' windows 'full=true'
manifest 1.3.0 1.0.0; lock 1.3.0 1.3.0 1.0.0
expect 'a registry crate that moves with our version' windows 'full=true'
manifest 1.3.0 1.0.0; lock 1.3.0 1.2.0 1.0.0; echo 'serde = "1"' >> crates/biorouter/Cargo.toml
expect "a version bump and a crate's own manifest" windows 'full=true'
lock 1.3.0 1.2.0 1.0.0
expect 'a lockfile that disagrees with the manifest' windows 'full=true'
git rm -q Cargo.lock
expect 'a deleted lockfile' windows 'full=true'
echo 'channel = "1.93"' >> rust-toolchain.toml
expect 'the toolchain' windows 'full=true'
echo 'B = "2"' >> .cargo/config.toml
expect 'the Cargo configuration' windows 'full=true'

# Code that names the OS, or holds a cfg for it, takes that OS's full suite. An
# integration test file and a document do not.
echo '// two' > crates/biorouter/src/session/store.rs
expect 'ordinary code' windows 'full=false'
echo '// two' > crates/biorouter-sandbox/src/windows/acl.rs
expect 'a path that names Windows' windows 'full=true'
git mv crates/biorouter-sandbox/src/windows/acl.rs crates/biorouter-sandbox/src/acl.rs
expect 'a file moved out of a Windows path' windows 'full=true'
echo '#[cfg(windows)]' > crates/biorouter-sandbox/tests/bounded_fs.rs
expect "the sandbox's integration tests" windows 'full=false'
echo two > docs/page.md
expect 'a document' windows 'full=false'
echo '#[cfg(windows)]' > crates/biorouter/src/session/store.rs
expect 'a Windows cfg' windows 'full=true'
echo '#[cfg(windows)]' > crates/biorouter/src/session/store.rs
expect 'a Windows cfg, on a Mac' macos 'full=false'
echo '#[cfg(target_os = "macos")]' > crates/biorouter/src/session/store.rs
expect 'a macOS cfg' macos 'full=true'

# What cannot be read takes the full suite.
answer 'no base commit' windows 'full=true'
answer 'no base commit' macos 'full=true'
CI_FULL_SUITE=true answer 'a push to main, a nightly or ci:full' windows 'full=true'
manifest 1.3.0 1.0.0; lock 1.3.0 1.2.0 1.0.0
git add -A
git commit -qm 'a bump whose base cannot be read'
object=$(git rev-parse HEAD^1:Cargo.lock)
rm -f ".git/objects/${object:0:2}/${object:2}"
answer 'a version bump whose base lockfile is missing' windows 'full=true'

# held <step> <line>...: the lines that follow a step's name in rust.yml.
held() {
  local step=$1 got want
  shift
  got=$(grep -A"$#" -F -- "- name: $step" "$workflow" | tail -n +2) || got=
  want=$(printf '        %s\n' "$@")
  if [ "$got" != "$want" ]; then
    printf '%s\n' "rust.yml's step '$step' changed. Expected:" "$want" "Found:" "$got" >&2
    failed=1
  fi
}
# Whatever the change touches, a run that does not get the full Windows suite runs
# the transfer coordinator's test. No list of paths may choose it (2026-12-22). The
# console-window test runs in both. The step that builds the two together only saves
# time, so its failure must not keep either of them from running.
held 'Build the transfer and hostname tests once' \
  "if: steps.suite.outputs.full != 'true'" 'continue-on-error: true'
held 'Transfer coordinator publication on Windows' "if: steps.suite.outputs.full != 'true'"
held 'Build the Copilot hostname test' 'id: hostname_test' 'if: ${{ !cancelled() }}'
held 'Copilot hostname lookup never creates a Windows child console' \
  "if: \${{ !cancelled() && steps.hostname_test.outcome == 'success' }}"
# Every full Windows suite holds the hostname gate on MSVC, chosen or labelled.
held 'No Windows-unsafe dependency hostname calls' \
  "if: \${{ !cancelled() && steps.suite.outputs.full == 'true' }}"

[ "$failed" = 0 ] && echo 'the OS suite chooser makes every expected choice'
exit "$failed"
