#!/usr/bin/env bash
# Build the CLI-only Linux packages (.deb + .rpm) — just the headless
# `biorouter` CLI, `biorouterd` daemon and Crew SSH broker, no Electron/GUI.
#
# Prereqs: the linux-gnu binaries must already exist (built by
# `scripts/release.sh backends <ver>`):
#   target/x86_64-unknown-linux-gnu/release/{biorouter,biorouterd,biorouter-crew}
#
# The browser interface bundle is built HERE, on the host, because nothing else
# in the CLI-only path runs npm. That makes this script share the GUI packaging
# phases' ordering constraint: a host-native ui/desktop/node_modules is
# required, so run it BEFORE `release.sh linux`/`windows` (which leave a
# Linux-flavoured tree behind) or re-run `npm ci` in between.
#
# Usage: scripts/build-cli-linux-packages.sh <version>
# Output:
#   dist/cli/biorouter-cli_<version>_amd64.deb
#   dist/cli/biorouter-cli-<version>-1.x86_64.rpm
#
# Each package is then smoke-tested in a clean container (install + run
# `biorouter --version`, the dictation self test and status, and `biorouter doctor`) so we
# only ship functional artifacts.
#
# The dictation self test (scripts/dictation-self-test.sh) loads the vendored
# test model and voice detector into the installed `biorouter` and `biorouterd`
# and decodes jfk.wav offline: the proof that the engine in each package loads
# and runs on its target. ROSETTA_ADVERTISE_AVX=1 lets Docker Desktop's amd64
# emulation on an Apple Silicon release Mac report AVX2 to the engine if its
# emulator would otherwise hide it; an x86 host ignores it.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

VERSION="${1:?usage: build-cli-linux-packages.sh <version>}"
REL="target/x86_64-unknown-linux-gnu/release"
DESK="ui/desktop"
WEB="$DESK/src/web"
ESBUILD_DIR="target/cli-helpers/linux-x64"
CREW_BROKER_DIR="target/crew-broker/linux-x86_64"
OUT="dist/cli"
DEB="$OUT/biorouter-cli_${VERSION}_amd64.deb"
RPM="$OUT/biorouter-cli-${VERSION}-1.x86_64.rpm"
NFPM_IMAGE="goreleaser/nfpm:latest"

log() { printf '\033[1;36m[cli-pkg]\033[0m %s\n' "$*"; }
die() { printf '\033[1;31m[cli-pkg] %s\033[0m\n' "$*" >&2; exit 1; }
BR_HINT_LABEL="cli-pkg"
# shellcheck source=scripts/lib/dependency-hint.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib/dependency-hint.sh"

# No speech model ships in a package (R6, PR-11): in both smoke containers every file the
# installed package lists (`dpkg -L`, `rpm -ql`) is read for the legacy ggml magic (`lmgg`
# on disk), wherever packaging put it, and an empty list fails. The binary size ceilings,
# which catch a speech model compiled into a binary, live in
# scripts/smoke-test-release-artifacts.sh, which `release.sh verify` runs on these packages.
# `set -x` is off while the list is read, so the log stays short.
# shellcheck disable=SC2016
GGML_SCAN='ggml_magic_at() {
  [ "$(head -c 4 "$1" | LC_ALL=C tr -d "\000")" = lmgg ]
}
scan_ggml_list() {
  local f n=0 trace=$-
  set +x
  while IFS= read -r f; do
    [ -f "$f" ] && [ ! -L "$f" ] || continue
    n=$((n + 1))
    if ggml_magic_at "$f"; then
      echo "a speech model file ships in the package: $f" >&2
      return 1
    fi
  done
  if [ "$n" -eq 0 ]; then
    echo "scan_ggml_list: the package lists no files" >&2
    return 1
  fi
  case $trace in *x*) set -x ;; esac
}'

# `biorouter dictation status --format json`, written by a smoke container to
# $OUT/dictation-status-<distro>.json, must be schema 1 with no model installed
# (nothing is ever installed with a package) and no terminal microphone: the capture
# probe finds no sound system in the container (`capture.reason` is `no_audio_system`
# from PR-25). The file is removed after the check, so only the packages stay in $OUT.
check_dictation_status() {
  local file="$ROOT/$OUT/dictation-status-$1.json"
  [ -s "$file" ] || die "the $1 smoke container wrote no dictation status"
  python3 -I "$ROOT/scripts/check-dictation-status-json.py" --expect-capture-reason no_audio_system \
    --expect-no-models "$file" || die "dictation status in the $1 package is not schema 1"
  rm -f "$file"
}


br_require_command docker "The deb and rpm are built inside a container."
docker info >/dev/null 2>&1 || br_dependency_die docker "docker daemon is not running" \
  "The docker CLI is installed but cannot reach a daemon. Start Docker Desktop (or dockerd) and retry."
br_require_command npm "The browser interface bundle is built with npm run build:web."
br_require_command node "The pinned esbuild helper is verified and staged with Node."
[ -f "$REL/biorouter" ]  || die "missing $REL/biorouter — run: scripts/release.sh backends $VERSION"
[ -f "$REL/biorouterd" ] || die "missing $REL/biorouterd — run: scripts/release.sh backends $VERSION"
[ -f "$REL/biorouter-crew" ] || die "missing $REL/biorouter-crew — run: scripts/release.sh backends $VERSION"
# Checked here because a missing bind mount source becomes an empty directory in the container.
[ -f "$ROOT/vendor/whisper.cpp/source/samples/jfk.wav" ] && [ -f "$ROOT/scripts/dictation-self-test.sh" ] \
  || die "missing the dictation self test or its fixtures (vendor/whisper.cpp/source, scripts/dictation-self-test.sh)"
# The bytes about to be packaged, not the ones a build step once checked: a broker without the
# default `join-by-name` feature passes every smoke test below and lets nobody join by invitation.
bash "$ROOT/scripts/check-crew-broker-join.sh" "$REL/biorouter-crew" \
  || die "$REL/biorouter-crew was built without the join-by-name feature"
# The copy the Crew setup service installs on a server, with its manifest (OW-9;
# packaging/biorouter-cli.yaml ships it under /usr/libexec/biorouter/crew-broker).
log "staging the Crew broker and its manifest ($CREW_BROKER_DIR)"
bash "$ROOT/scripts/stage-crew-broker.sh" "$REL/biorouter-crew" "$CREW_BROKER_DIR" \
  || die "could not stage $REL/biorouter-crew for the Crew setup service"

python3 "$ROOT/scripts/computer-use-runtime.py" verify linux-x64
# The engine release the payload carries, which each smoke test asks the installed
# helper for (it prints one JSON envelope and touches no desktop).
COPILOT_VERSION="$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))["upstream_version"])' "$ROOT/vendor/agent-desktop/pin.json")"

mkdir -p "$OUT"
rm -f "$DEB" "$RPM"

# ── 0. Build the browser interface bundle (shipped at /usr/share/biorouter/web)
# `biorouterd` serves this to a browser when `biorouter serve` points it there,
# so a CLI package without it can run a terminal session and nothing else.
# Always rebuilt: a stale src/web from an older checkout is as wrong as none.
log "building browser interface bundle ($WEB)"
( cd "$DESK" && npm run build:web )
[ -s "$WEB/index.html" ] || die "npm run build:web produced no $WEB/index.html"
[ -d "$WEB/assets" ] || die "npm run build:web produced no $WEB/assets — the bundle would serve a blank page"

log "staging verified esbuild for Linux x64 ($ESBUILD_DIR)"
node - "$ESBUILD_DIR" <<'NODE'
const { fetchEsbuild } = require('./ui/desktop/scripts/fetch-esbuild');
fetchEsbuild('linux', 'x64', { binDir: process.argv[2] });
NODE
[ -x "$ESBUILD_DIR/esbuild" ] || die "esbuild was not staged executable"

# ── 1. Build deb + rpm with nfpm (no root needed) ─────────────────────────────
log "building deb + rpm with nfpm ($VERSION)"
docker run --rm -e VERSION="$VERSION" -v "$ROOT":/work -w /work "$NFPM_IMAGE" \
  package -f packaging/biorouter-cli.yaml -p deb -t "$DEB"
docker run --rm -e VERSION="$VERSION" -v "$ROOT":/work -w /work "$NFPM_IMAGE" \
  package -f packaging/biorouter-cli.yaml -p rpm -t "$RPM"

[ -f "$DEB" ] || die "deb was not produced"
[ -f "$RPM" ] || die "rpm was not produced"
log "deb: $DEB ($(du -h "$DEB" | cut -f1))"
log "rpm: $RPM ($(du -h "$RPM" | cut -f1))"

# ── 2. Smoke-test the .deb on a clean Debian system ───────────────────────────
log "smoke-testing .deb on debian:bookworm-slim"
docker run --rm --platform linux/amd64 -e ROSETTA_ADVERTISE_AVX=1 -v "$ROOT/$OUT":/pkg \
  -e "GGML_SCAN=$GGML_SCAN" \
  -v "$ROOT/vendor/whisper.cpp":/whisper.cpp:ro \
  -v "$ROOT/scripts/dictation-self-test.sh":/smoke/dictation-self-test.sh:ro \
  debian:bookworm-slim bash -euxc '
  apt-get update -q
  apt-get install -y --no-install-recommends "/pkg/'"$(basename "$DEB")"'"
  BIOROUTER_DEV_PROFILE_ROOT=$(mktemp -d)
  export BIOROUTER_DISABLE_KEYRING=true BIOROUTER_DEV_PROFILE_ROOT
  eval "$GGML_SCAN"
  dpkg -L "$(dpkg-deb -f "/pkg/'"$(basename "$DEB")"'" Package)" | scan_ggml_list
  test -x /usr/libexec/biorouter/computer-use/agent-desktop
  test -s /usr/libexec/biorouter/computer-use/manifest.json
  test -s /usr/libexec/biorouter/computer-use/LICENSE.agent-desktop
  /usr/libexec/biorouter/computer-use/agent-desktop version | grep -q "\"ok\":true,\"command\":\"version\",\"data\":{.*\"version\":\"'"$COPILOT_VERSION"'\""
  { dpkg -s at-spi2-core || rpm -q at-spi2-core; } >/dev/null 2>&1
  command -v biorouter && command -v biorouterd && command -v biorouter-crew
  biorouter --version
  biorouterd --version
  bash /smoke/dictation-self-test.sh --fixtures /whisper.cpp/source --expect-backend cpu "$(command -v biorouter)" "$(command -v biorouterd)"
  HOME=$(mktemp -d) biorouter dictation status --format json >"/pkg/dictation-status-$(. /etc/os-release && echo "$ID").json"
  test -x /usr/libexec/biorouter/esbuild
  test "$(/usr/libexec/biorouter/esbuild --version)" = "'"$(node -p "require('./ui/desktop/scripts/fetch-esbuild').ESBUILD_VERSION")"'"
  printf "console.log(1);\n" >/tmp/app.ts
  /usr/libexec/biorouter/esbuild /tmp/app.ts --bundle --outfile=/tmp/app.js
  test -s /tmp/app.js
  crew_version=$(biorouter-crew --version)
  case "$crew_version" in "biorouter-crew "*) ;; *) exit 1 ;; esac
  biorouter-crew --help
  broker=/usr/libexec/biorouter/crew-broker/linux-x86_64
  crew_sha=$(sha256sum /usr/bin/biorouter-crew | cut -d" " -f1)
  test -x "$broker/biorouter-crew"
  test "$(sha256sum "$broker/biorouter-crew" | cut -d" " -f1)" = "$crew_sha"
  grep -Fq "\"sha256\": \"$crew_sha\"" "$broker/manifest.json"
  test "$("$broker/biorouter-crew" --version)" = "$crew_version"
  biorouter doctor --no-update --format json >/dev/null
  test -s /usr/share/biorouter/web/index.html
  test -n "$(ls -A /usr/share/biorouter/web/assets)"
  echo "DEB_SMOKE_OK"
' | grep -q DEB_SMOKE_OK || die "deb smoke test FAILED"
log "deb smoke test passed ✓"
check_dictation_status debian

# ── 3. Smoke-test the .rpm on a clean Rocky Linux system ──────────────────────
log "smoke-testing .rpm on rockylinux:9"
docker run --rm --platform linux/amd64 -e ROSETTA_ADVERTISE_AVX=1 -v "$ROOT/$OUT":/pkg \
  -e "GGML_SCAN=$GGML_SCAN" \
  -v "$ROOT/vendor/whisper.cpp":/whisper.cpp:ro \
  -v "$ROOT/scripts/dictation-self-test.sh":/smoke/dictation-self-test.sh:ro \
  rockylinux:9 bash -euxc '
  dnf install -y "/pkg/'"$(basename "$RPM")"'"
  BIOROUTER_DEV_PROFILE_ROOT=$(mktemp -d)
  export BIOROUTER_DISABLE_KEYRING=true BIOROUTER_DEV_PROFILE_ROOT
  eval "$GGML_SCAN"
  rpm -ql "$(rpm -qp --qf "%{NAME}" "/pkg/'"$(basename "$RPM")"'")" | scan_ggml_list
  test -x /usr/libexec/biorouter/computer-use/agent-desktop
  test -s /usr/libexec/biorouter/computer-use/manifest.json
  test -s /usr/libexec/biorouter/computer-use/LICENSE.agent-desktop
  /usr/libexec/biorouter/computer-use/agent-desktop version | grep -q "\"ok\":true,\"command\":\"version\",\"data\":{.*\"version\":\"'"$COPILOT_VERSION"'\""
  { dpkg -s at-spi2-core || rpm -q at-spi2-core; } >/dev/null 2>&1
  command -v biorouter && command -v biorouterd && command -v biorouter-crew
  biorouter --version
  biorouterd --version
  bash /smoke/dictation-self-test.sh --fixtures /whisper.cpp/source --expect-backend cpu "$(command -v biorouter)" "$(command -v biorouterd)"
  HOME=$(mktemp -d) biorouter dictation status --format json >"/pkg/dictation-status-$(. /etc/os-release && echo "$ID").json"
  test -x /usr/libexec/biorouter/esbuild
  test "$(/usr/libexec/biorouter/esbuild --version)" = "'"$(node -p "require('./ui/desktop/scripts/fetch-esbuild').ESBUILD_VERSION")"'"
  printf "console.log(1);\n" >/tmp/app.ts
  /usr/libexec/biorouter/esbuild /tmp/app.ts --bundle --outfile=/tmp/app.js
  test -s /tmp/app.js
  crew_version=$(biorouter-crew --version)
  case "$crew_version" in "biorouter-crew "*) ;; *) exit 1 ;; esac
  biorouter-crew --help
  broker=/usr/libexec/biorouter/crew-broker/linux-x86_64
  crew_sha=$(sha256sum /usr/bin/biorouter-crew | cut -d" " -f1)
  test -x "$broker/biorouter-crew"
  test "$(sha256sum "$broker/biorouter-crew" | cut -d" " -f1)" = "$crew_sha"
  grep -Fq "\"sha256\": \"$crew_sha\"" "$broker/manifest.json"
  test "$("$broker/biorouter-crew" --version)" = "$crew_version"
  biorouter doctor --no-update --format json >/dev/null
  test -s /usr/share/biorouter/web/index.html
  test -n "$(ls -A /usr/share/biorouter/web/assets)"
  echo "RPM_SMOKE_OK"
' | grep -q RPM_SMOKE_OK || die "rpm smoke test FAILED"
log "rpm smoke test passed ✓"
check_dictation_status rocky

log "CLI-only Linux packages built and verified:"
log "  $DEB"
log "  $RPM"
