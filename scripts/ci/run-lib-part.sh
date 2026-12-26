#!/usr/bin/env bash
# Cargo's test runner in rust.yml's `lib-tests` job.
#
#   LIB_PART=biorouter|others|all  run-lib-part.sh TEST_BINARY [ARGS...]
#
# A pull request runs that job twice at once, as `biorouter` and `others`. Both give
# Cargo the same command, so both fit the cache `main` writes, and Cargo starts this
# script in place of each test binary. Each job then runs its own part: the `biorouter`
# crate, or every other crate. build-lib-part.sh leaves out the same crates' compiles.
#
# Any other LIB_PART runs everything. So a new crate runs in `others` without an edit,
# and a misspelt part runs too much rather than too little.
# scripts/ci/test-run-lib-part.py, in the `guards` job, holds that every library runs
# in exactly one part.
set -euo pipefail
case "${LIB_PART:-all}/$CARGO_PKG_NAME" in
  biorouter/biorouter) ;;
  biorouter/* | others/biorouter)
    echo "not run here: $CARGO_PKG_NAME, which the other 'lib tests (ubuntu, ...)' job runs"
    exit 0
    ;;
esac
exec "$@"
