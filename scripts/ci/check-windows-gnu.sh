#!/usr/bin/env bash
# Run both Windows GNU checks in the container prepared by cross_windows.
set -euo pipefail

if [[ $# -ne 2 || $1 != --target || $2 != x86_64-pc-windows-gnu ]]; then
  echo "expected --target x86_64-pc-windows-gnu" >&2
  exit 2
fi

# A failed workspace check must still leave the hostname gate visible.
check=0
hostname=0
echo "::group::Cargo check ($2)"
cargo check --workspace --all-targets --locked "$@" || check=$?
echo "::endgroup::"
echo "::group::No Windows-unsafe dependency hostname calls ($2)"
# The hostname gate (#461) denies the methods listed in clippy.toml for the
# workspace's libraries and binaries. Keep the --target from cross_windows
# before -- so Cargo sees it. Later arguments go to clippy-driver.
cargo clippy --workspace --lib --bins --locked "$@" -- -D clippy::disallowed_methods || hostname=$?
echo "::endgroup::"

echo "Windows GNU exit codes: cargo check=$check, hostname clippy=$hostname"
if (( check != 0 )); then
  echo "::error::Windows GNU cargo check exited $check"
fi
if (( hostname != 0 )); then
  echo "::error::Windows GNU hostname clippy exited $hostname"
fi
# Report both codes above and return the first failure.
exit "$((check != 0 ? check : hostname))"
