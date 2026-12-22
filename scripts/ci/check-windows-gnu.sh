#!/usr/bin/env bash
# Check every windows-gnu target, test code included, and refuse the hostname call
# that is unsafe on Windows in the code this compiles, in the container prepared by
# cross_windows.
set -euo pipefail

if [[ $# -ne 2 || $1 != --target || $2 != x86_64-pc-windows-gnu ]]; then
  echo "expected --target x86_64-pc-windows-gnu" >&2
  exit 2
fi

# Clippy is the compiler's own check with lints added, so `--all-targets` here is
# also `cargo check --workspace --all-targets`. That was a command of its own until
# 2026-12-22, and it checked the whole workspace a second time.
#
# Two things fail this besides an error from the compiler:
#   * `disallowed_methods` is the hostname gate (#461). clippy.toml lists the
#     methods. It covers test code as well since the two commands became one.
#   * `correctness` is the group Clippy denies by itself. The hostname command
#     always had it, so it is named here to stay.
#
# This is not every line that ships. Compiling the tests turns on the features the
# dev-dependencies ask for (`test-support`, `privacy-test-auth`), so a branch such as
# `cfg(not(feature = "test-support"))` is left out of this pass, and the hostname
# command, which built libraries and binaries alone, did compile it. The socket gate
# compiles those branches on every pull request, for this target, and holds both
# lints there (scripts/clippy-non-inheritable/clippy.toml, gate.py).
#
# The rest of Clippy's defaults only warn, and `-A clippy::all` drops them. The last
# flag wins, so it comes first.
#
# `--keep-going` lets the other crates finish after one fails, so an error in one
# place does not hide a hostname call in another. Keep the --target from
# cross_windows before `--`: Cargo reads what is before it, clippy-driver the rest.
exec cargo clippy --workspace --all-targets --keep-going --locked "$@" -- \
  -A clippy::all -D clippy::correctness -D clippy::disallowed_methods
