# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

**BioRouter** is an AI-powered integrated research environment for biomedical discovery built by UCSF's Baranzini Lab. It unifies multiple LLM providers, AI agents, MCP-based extensions, and customizable workflows into a single extensible tool. The architecture has three layers: Interface (Electron GUI or CLI) → Agent (reasoning loop with session state) → Extensions (pluggable MCP servers providing tools).

## Tech Stack

- **Backend:** Rust workspace (`crates/`) with Rust 1.92 (see `rust-toolchain.toml`)
- **Frontend:** Electron + React 19 + TypeScript, built with Vite and packaged via Electron Forge
- **Task runner:** `just` (see `Justfile` for all available tasks)
- **Node requirement:** Node 24+

## Key Commands

### Development

```bash
source bin/activate-hermit      # Activate hermit environment (run first)
cargo build                     # Debug build of Rust backend
just install-deps               # Install npm/Yarn deps (run once)
just run-ui                     # Build backend + frontend and launch GUI
just run-dev                    # Build debug (not release) backend + launch GUI
just run-server                 # Run REST API server only (biorouterd)
just run-ui-only                # Run frontend without rebuilding backend
just debug-ui                   # Run frontend against external backend
just debug-server               # Run server with secret=test (pairs with debug-ui)
just debug-ui-main-process      # Run UI with Chrome DevTools on localhost:9229
```

### Testing

```bash
cargo test                                      # Run all Rust tests
cargo test -p biorouter-mcp                     # Run tests for a single crate
cargo test --test mcp_integration_test          # Run MCP integration tests
just record-mcp-tests                           # Re-record MCP test cassettes
cd ui/desktop && npm run test:run               # Run frontend unit tests (Vitest)
cd ui/desktop && npm run test-e2e               # Run Playwright E2E tests
```

**What CI runs.** Full table, timings and the reasons:
[`docs/testing/continuous-integration.md`](docs/testing/continuous-integration.md).
- **Every pull request** runs the whole workspace on ubuntu, split across jobs that run at once:
  two library jobs, `lib tests (ubuntu, biorouter)` and `lib tests (ubuntu, others)` (both build
  with `cargo test --workspace --lib`, and `scripts/ci/run-lib-part.sh` runs the `biorouter` crate
  in one and every other crate in the other), and three `integration (ubuntu, N/3)`
  shards (the bin targets, Ollama, sandbox, and every `tests/*.rs` binary **except** the
  exclusion table inside the `cargo test (integration binaries, no network)` step; shard 3 also
  checks the `serve` browser contract and the generated API contract). That step runs in a
  loopback-only network namespace and never passes `--ignored`, so a new integration binary is
  covered the day it lands and a test that reaches the network fails there rather than passing
  while the third party is up. If a binary genuinely cannot run offline, put its live tests behind
  `#[ignore]`, or give it a line in that table saying why. The windows-gnu `cross-check` (one
  Clippy pass over every target, `scripts/ci/check-windows-gnu.sh`: the compile check, and the
  hostname-call gate on what it compiles) and the socket gate run on every pull request too. The
  socket gate forbids the hostname call as well, because the tests' features turn off a few
  production branches in that pass; keep `sys_info::hostname` in both `clippy.toml` files.
- **macOS and Windows** run only their OS-specific subset on a pull request (the sandbox suites;
  on Windows also the console-window test and the transfer coordinator's test), unless the change
  touches code specific to that OS,
  which `scripts/ci/choose-os-suite.sh` decides from the diff (a `cfg` for the OS in a changed
  hunk, a path naming it, and on Windows the dependency set), or the pull request carries the
  `ci:full` label (add it, then push). The full macOS and Windows suites run on every push to
  `main`, nightly and on dispatch, where the library tests and the integration binaries run unsplit
  (one job each) to hold fewer of the organisation's 20 runner slots. Vitest runs in the same three
  shards on a pull request, on `main` and on dispatch (`frontend.yml`, dealt by
  `ui/desktop/vitest.shard.config.mts`): in one job it outgrew its 40 minute limit. So a pull request
  that changes, say, a Windows-only branch deep inside a shared file without its `cfg` in view can
  still pass and turn `main` red; read `main`'s run after a merge.
- **A newer push to `main` cancels the older `main` run** (since 2026-11-14, owner's ruling), as a
  pull request's newer push always did. So an intermediate `main` commit can have **no CI result
  of its own**, and finding which merge broke `main` means running CI on the earlier commits:
  dispatch on a throwaway branch at that commit, never re-run the cancelled `main` run (it would
  cancel the current one). `docs/testing/continuous-integration.md` has the commands. The nightly,
  dispatches, releases and the website deploy are never cancelled by a push.
- **A change to the website only runs no Rust** (owner's rule, 2026-12-03). Website only means
  every changed path is under `landing/` or `docs/website/` and none is a site file the Rust build
  or its tests read (`RUST_READS` in `scripts/ci/website-only.sh`): `landing/registry.json`,
  `landing/credits.json`, the Baseten fixture, the feed builder, `landing/marketplace-search.js`,
  and every `.md` under `docs/website/`, because two lib tests walk every `.md` under `docs/`
  (`RUST_WALKS`). The pages (`docs/website/pages/*.html`, `shell.html`) stay website only. A
  symbolic link or a submodule, before or after the change, is never website only: those walks
  follow a link, so `docs/website/loop -> ..` would lead them anywhere.
  On such a pull request the `Changed paths` job answers true (false when the pull request carries
  the `ci:full` label) and every Rust job in `rust.yml` is
  skipped; `guards` and the gate still run, and the five required checks still report, because a
  job skipped by its own `if:` counts as passing. On such a push to `main`, `rust.yml` and
  `apps-smoke.yml` start no run (`on.push.paths`), so they cancel no older `main` run; `Frontend`
  (the site's checks, no Rust) and the deploy still run, and the deploy now carries the
  retired-name guard. It fails closed: the Rust jobs skip only on an answer of exactly `true`, so
  a `Changed paths` that fails before it answers, or an unreadable diff, runs everything, and the
  gate needs `Changed paths`, so any failure there is red. Never give `rust.yml`'s
  `pull_request` trigger a path filter: a workflow that never starts leaves its required checks
  pending forever.
  Rust code that reads a new site file adds it to `RUST_READS` and to both push filters (a
  pattern with `**/` is listed again with no folder there, as `docs/website/*.md`, a line the
  script derives), and
  Rust code that walks a folder holding site files (`docs/`, a site folder, or one inside it,
  with `read_dir`, `WalkDir`, `include_dir!` and the like) gets a `RUST_WALKS` line, or
  `website-only.sh --check` in `guards` fails. `--check` finds a site path written whole in one
  string (a format placeholder before it is fine) and a string that is only a site folder's name,
  as `join("landing")` has; a path put together any other way is not found, so write it whole.
  It reads only `.rs` files and `Cargo.toml`, never `scripts/` or the desktop UI build, and it
  finds a walk only where the folder's name and the call that lists files share a file, so a
  walk helper defined in another file defeats it.
  `--check` also holds `rust.yml`'s wiring: every job but `changes`, `guards` and the gate (the
  nightly ones included) needs `changes` and joins `!cancelled()` and
  `needs.changes.outputs.website_only != 'true'` to its `if:` with `&&`, the gate needs
  `changes`, `guards` and every ubuntu Rust job a pull request runs and fails on any result but
  success or skipped, and the workflow `env:` sets `CI_FULL_SUITE` (the `ci:full` label) as it
  is, with no job setting its own. `--self-test` seeds each fault, the removed
  wiring included, and fails if `--check` misses one. Both run in `guards`.
- **Required checks** are gate jobs that fail unless every job they name passed:
  `test (ubuntu-latest)` (`Changed paths`, guards, cross-check, socket gate, both lib jobs, the three
  shards) and `Unit tests (vitest)` (the vitest shards and `Static checks`, which carries the
  registry generator checks), plus
  `test (macos-latest)`, `test (windows-latest)` and `no-ai-coauthor`. Those five names are what
  branch protection requires: renaming one blocks every merge.
- Before 2026-09, `rust.yml` ran only the sandbox's integration target, so a green run said
  nothing about the rest of `tests/`; before 2026-11-13, one `test` job per OS ran everything in
  sequence and a pull request took 60 to 90 minutes.

**Tests never touch the OS credential store**, and need no `BIOROUTER_DISABLE_KEYRING` for it.
Every test binary that links `biorouter` swaps `keyring`'s default store for process memory before
`main` (`biorouter::keep_this_test_binary_off_the_os_credential_store!()`, invoked by each crate's
`src/test_sandbox.rs` and by every `tests/*.rs` of `biorouter` and `biorouter-acp`), because a
re-signed test binary raised a Keychain password dialog on every run. A new `tests/*.rs` without
it fails the census in `crates/biorouter/src/config/test_binary_credentials.rs`; see
[`docs/security/secret-storage.md`](docs/security/secret-storage.md#tests-never-use-the-credential-store).

### Code Quality

```bash
cargo fmt                           # Format Rust code
./scripts/clippy-lint.sh            # Run clippy linter
cd ui/desktop && npm run lint:check   # tsc + ESLint + themes/contrast/tokens — NOT Prettier
cd ui/desktop && npm run format:check # Prettier; nothing else runs it, CI included
just check-everything               # Run all style/lint checks
```

⚠ **Frontend formatting is not enforced anywhere.** `lint:check` resolves to
`typecheck && eslint && check:themes && check:contrast && check:tokens &&
check:settings-registry && check:shortcuts`, with no Prettier, and no workflow under
`.github/workflows/` invokes Prettier either.
Two things look like they do and do not: `just check-everything` prints
"Checking UI code formatting..." and then runs `lint:check`; and the
`lint-staged` block in `ui/desktop/package.json` runs `prettier --write` but
nothing triggers it — `prepare` runs `husky` from `ui/desktop`, husky 9 exits
early when the current directory has no `.git` (`npm ci` prints `.git can't be
found`), and `.githooks/` holds only `commit-msg`. This line used to claim
`lint:check` was an "ESLint + Prettier check"; it never was, and the drift is
measurable: five files under `ui/desktop/src` failed `format:check` on `main`
on 2026-09-02, and four on 2026-09-11. Those four were reformatted that day
(formatting only), after which `format:check` passed with **0 failing files,
measured 2026-09-11**, and again on the redesign branch on 2026-10-11. That
meets the precondition this note used to set for
wiring `format:check` into `lint:check` or CI — whether to do it is a
maintainer's call — but nothing holds the count at zero, so re-measure right
before wiring it in: a gate that fails on arrival gets disabled rather than
obeyed. Until then, run `format:check` yourself before pushing frontend
changes.

⚠ **The retired-name guard** (`scripts/check-no-goose-block.sh`, R-31) fails
when any tracked file's text **or path** names the former upstream project or
its publisher. `NOTICE` is the only file allowed to (apart from the guard itself,
which has to spell what it looks for), because it keeps the license attribution
verbatim (owner ruling, 2026-10-11; `LICENSE` no longer carries a publisher
copyright line). It reads the tracked tree through
`git grep -I`, so ignored build output and binary files never trip it, and it
matches the publisher only by its company name, possessive, logo file names and
repository URLs, never the ordinary word "block". It runs in
`just check-everything`, in `rust.yml`'s `guards` job and in
`scripts/verify-docs.sh`. When it fires, remove the mention and write "the
former upstream" or "the legacy folder" instead; never widen its allowlist. The
one value the code still has to spell (the Windows legacy folder's author,
below in Configuration) is declared once per language, `LEGACY_APP_AUTHOR` in
`app_folder/mod.rs` and in `ui/desktop/src/utils/appFolder.ts`; everything else
says "the legacy folder" or builds the path from the constant.

### Build & Release

```bash
just release-binary     # macOS ARM64 release build
just release-intel      # macOS Intel release build
just make-ui            # Package Electron app (macOS ARM64)
just make-ui-linux      # Package for Linux (requires Docker)
just make-ui-windows    # Package for Windows (requires Docker)
just generate-openapi   # Regenerate OpenAPI spec from server routes
```

**macOS deployment target:** `.cargo/config.toml` sets `MACOSX_DEPLOYMENT_TARGET = "12.0"` for every cargo build, so the C and C++ code `cc` and CMake build (whisper.cpp for dictation among them) cannot strongly import an API newer than the binaries' declared minimum. `scripts/check-macos-deployment.sh` is the guard. Changing that file rebuilds every crate that reads the variable.

**Cargo build profiles** (defined in the root `Cargo.toml`):
- `release` — the default for `cargo build --release`, the Justfile, and the whole
  `scripts/release.sh` pipeline. Now sets `strip = true`, which removes the symbol
  table from shipped binaries (~13% smaller: biorouterd 124→108 MB, biorouter
  138→120 MB) with no runtime change. Debug info was already off. Every shipped
  artifact benefits automatically — no pipeline change needed.
- `release-dist` — `cargo build --profile release-dist`. Inherits `release` (so
  stripped) and adds thin LTO + 16 codegen-units for the smallest/fastest binary.
  Slower to compile, so it is opt-in. Intended as the final distribution profile;
  wiring `just release-binary`/`scripts/release.sh` to it is a safe follow-up once
  the macOS notarized packaging path has had a smoke test. **Measured 2026-08-20:
  still nothing invokes it** — `just release-binary` and all four `cargo build`
  lines in `scripts/release.sh` pass a plain `--release`. The comment in
  `Cargo.toml` claimed otherwise until this date; grep before believing either.
- `quick` — `cargo build --profile quick`. opt-level 1 + max codegen-units +
  incremental, for fast iteration on optimized builds. Everyday dev still uses the
  debug `cargo build` / `cargo check`.

### Releasing (cross-platform)

**Automated path (preferred): `scripts/release.sh` and the `release` workflow.**
The pipeline — version bump → compile all 4 backends → sign + **notarize** the
app inside both macOS dmgs, then sign, **notarize** and staple each dmg container
itself (since v1.94.8; through v1.94.7 the containers were plain disk images) →
package Windows zip + Linux deb/rpm + CLI-only deb/rpm →
verify → **draft** the GitHub release — is encoded in
[`scripts/release.sh`](scripts/release.sh). Note where it stops: `all` ends at a
*draft*, not a published release, because publication is gated on a native
Windows smoke run (see the Publish bullet below). It bakes in every
hard-won invariant below (Node-24 dmg maker, winpthread + `LZMA_API_STATIC`
cross-compile fixes, one-platform-at-a-time staging, Linux-last node_modules
order, auto-installing the `appdmg` dmg dep, notarization creds read from
`notarization/APPLE_DEVELOPER_NOTES.md`).

```bash
scripts/release.sh all 1.80.1          # every build/verify phase, ending at the draft
scripts/release.sh all patch           # same, version resolved from the current Cargo version
# or one phase at a time (resumable):
scripts/release.sh bump 1.80.1
scripts/release.sh bump patch          # major | minor | patch also accepted
scripts/release.sh mac-backends 1.80.1 # mac arm64/x64 + signed helpers; adopt-ci supplies Linux/Windows
# scripts/release.sh backends 1.80.1   # optional: build all four targets locally
scripts/release.sh linux-backend 1.80.1 # just the linux x86_64 backend (re-runnable)
scripts/release.sh mac-arm64 1.80.1    # sign + notarize the app, then the dmg
scripts/release.sh mac-intel 1.80.1
scripts/release.sh windows 1.80.1
scripts/release.sh linux 1.80.1        # GUI deb + rpm; run LAST (corrupts node_modules)
scripts/release.sh cli-linux 1.80.1    # CLI-only deb + rpm, no GUI (biorouter + biorouterd + the web bundle)
scripts/release.sh mac-manifest 1.80.1 # latest-mac.yml for electron-updater
scripts/release.sh verify 1.80.1
scripts/release.sh draft 1.80.1        # draft GitHub release with all 11 assets + notes
scripts/release.sh publish 1.80.1      # flip the draft live (gated on the Windows smoke run)
```

**Version arguments** (`bump` and `all` only):
- `major` / `minor` / `patch` are resolved against the current `Cargo.toml`
  version. `minor-minor` is an accepted alias for `patch`.
- A bump that would move the version **backwards** dies with *"refusing to bump
  BACKWARDS"* — electron-updater compares versions, so a regression would strand
  clients. Pass the literal version again if the move is deliberate.
- The keywords are rejected on every phase after `bump`, which needs the explicit
  version the tree is **already at**: `bump` has rewritten the version, so `minor`
  would now resolve against the new value and name a release that does not exist.

For an agent-orchestrated run (each phase as a verified subagent that stops on
the first failure), use the **`release` workflow** in
[`.claude/workflows/release.js`](.claude/workflows/release.js):
`Workflow({ name: 'release', args: { version: '1.80.1' } })`. After a release,
restore a mac-native node_modules: `cd ui/desktop && rm -rf node_modules && npm ci` (**`ci`, not
`install`** — see the bullet below).

The detailed manual steps and the reasoning behind each invariant follow.

- **Version bump**: edit 6 files — `Cargo.toml`, `ui/desktop/package.json`, `ui/desktop/package-lock.json` (2 occurrences), `ui/desktop/openapi.json`, and `README.md` (the badge URL `badge/version-X.Y.Z-tan.svg` **and** the `alt="Version X.Y.Z"` text — two substitutions). Then `cargo check` to refresh `Cargo.lock`. (`scripts/release.sh bump <ver>` does all of it.)
- **One version, three binaries (CLI = daemon = GUI)**: the version lives in exactly one source of truth — `[workspace.package].version` in `Cargo.toml`. The CLI (`biorouter`), the daemon (`biorouterd`), and the core library all use `version.workspace = true`, so the three Rust binaries can **never** disagree at build time — they are compiled from the same workspace version (surfaced via `env!("CARGO_PKG_VERSION")`). The desktop GUI keeps its own copy in `ui/desktop/package.json` (+ two in `package-lock.json`, one in `openapi.json`), and `README.md` carries a version badge; `release.sh bump` rewrites all of them in lockstep. `scripts/check-version-consistency.sh` (run by `just check-everything` / `just check-versions`) is the guard that fails CI if any desktop JSON **or the README badge** drifts from the Cargo version, or if a crate ever hardcodes its own `version` instead of inheriting the workspace one. The badge was brought under the tooling late, and the reason is instructive: unguarded, it had silently drifted to 1.87.2 while the tree was on 1.88.6 — three releases stale on the first thing a repo visitor reads. **Do not hand-edit a single version file** — always use `scripts/release.sh bump <ver>` so all six stay in sync.
- **Runtime CLI-vs-app drift** (the "Biorouter CLI Update 1.20.0 → 1.85.1" prompt): the GUI bundles a `biorouterd` that always matches the app, but the user's terminal `biorouter` is a *separately installed* binary that can lag. This is an install-state mismatch, not a source-version bug — the in-app "Biorouter CLI Update" card re-installs/symlinks the matching CLI (in a dev tree it points `~/.local/bin/biorouter` at `target/debug/biorouter`). The source versions are already linked; only the on-PATH install can be stale.
- **macOS dmg maker needs hermit's Node *and* hermit's npm**: the `macos-alias` / `appdmg` native modules only build under hermit's Node (v24), not a newer Homebrew Node — run all packaging under `source bin/activate-hermit`. ⚠ **The npm version matters as much as the node version**, which this line said nothing about until a 1.89.5 phase died on it: `appdmg` is an *optional* dependency of `electron-installer-dmg`, npm skips an optional dep whose install fails rather than failing the install, and a newer npm blocks native install scripts by default — so a **green `npm ci` does not imply `appdmg` is present**. Check `npm --version` is hermit's (11.x), not the system npm. If the dmg maker dies with `Cannot find module 'appdmg'` or a `NODE_MODULE_VERSION` mismatch: `(cd ui/desktop && npm ci && npm rebuild macos-alias ds-store)` — **`ci`, not `install`**, for the same lockfile reason as the bullet below; this line recommended `install` for a long time and was wrong.
- **Cross-compile link fixes** (windows-gnu / linux-gnu, in the Justfile + `release.sh`): `aws-lc-sys` needs winpthread appended *after* the rlibs on the mingw link line (linker wrapper); `lzma-sys` (via `xz2`, the `.brkb` path) needs `LZMA_API_STATIC=1` so it statically builds bundled liblzma instead of the host one. Run the docker cross builds with the system docker (hermit does **not** shadow it).
- **macOS sign + notarize**: set `APPLE_ID` and `APPLE_APP_SPECIFIC_PASSWORD` on the `npm run bundle:default` / `bundle:intel` invocation. Signing identity is the UCSF Developer ID Application (team `F3YYBXAFJ8`). That signs and notarizes the **app**; the dmg forge's maker writes around it is unsigned. `release.sh mac-arm64` / `mac-intel` then sign that dmg with the same identity, notarize it with `notarytool` and staple it (`sign_notarize_staple_dmg`, since v1.94.8), before its bytes are recorded, and `verify` refuses a dmg that is not signed by the team, stapled and assessed by `spctl` as a notarized Developer ID. A dmg built by an npm script alone (`bundle:default`, `bundle:intel`, `bundle:dmg`, `bundle:intel-dmg`) is not signed. ⚠ The `spctl` check reads the `source=` line, not only the exit status: with Gatekeeper assessments turned off (`spctl --status` reads "assessments disabled", as on the release Mac in December 2026) `spctl` accepts any file, an unsigned dmg included.
- **Intel macOS requires `just release-intel` first**. `bundle:intel` does NOT cross-compile the Rust backend — it repackages whatever is in `ui/desktop/src/bin/`. Without `target/x86_64-apple-darwin/release/{biorouter,biorouterd}`, `prepare-platform-binaries.js` falls through to the arm64 build and ships an Intel dmg that crashes on Intel Macs with "bad CPU type." Always run `just release-intel` (or have a recent `target/x86_64-apple-darwin/release/` build) immediately before `npm run bundle:intel`. Verify with `file ui/desktop/out/Biorouter-darwin-x64/Biorouter.app/Contents/Resources/bin/biorouter` — must say `x86_64`, not `arm64`. Same rule applies symmetrically: `bundle:default` needs `target/release/` to be the arm64 build (`just release-binary` or `just copy-binary`).
- **Build platforms one at a time** — every bundle writes to `ui/desktop/src/bin/` and clobbers the others. After any non-mac build, run `just release-binary` (or `just copy-binary`) to restore the local arm64 binary.
- **After Linux/Windows Docker builds**, the on-disk `ui/desktop/node_modules` is Linux-flavored — the macOS bundle then fails with `@rollup/rollup-darwin-arm64` missing, and so does `npx vitest`, with a `MODULE_NOT_FOUND` inside `rollup/dist/native.js` that looks nothing like a platform problem. Fix: `cd ui/desktop && rm -rf node_modules && npm ci`.
  ⚠ **`npm ci`, never `npm install`.** `install` rewrites `package-lock.json`, and the next cross build runs `npm ci` inside the container, which refuses a lockfile that disagrees with `package.json` — so the quick fix here breaks the next Linux/Windows build instead. This line said `npm install` for a long time; it was wrong.
- **`macos-alias` `NODE_MODULE_VERSION` mismatch** during forge `make`: `cd ui/desktop && npm rebuild macos-alias`.
- **Unmount any stale `/Volumes/Biorouter*` mounts before the dmg step** — leftover mounts cause `cp: Operation not permitted` and abort `electron-forge maker-dmg`.
- **Do not hand-roll the dmg via `hdiutil create`** — it skips the `Applications` symlink and the background-image layout that `electron-forge maker-dmg` adds. If `bundle:default` fails at the dmg step, fix the underlying cause (usually a stale `/Volumes` mount) and re-run, don't `hdiutil` over it.
- **Release assets — exactly 11**: the 6 GUI artifacts `Biorouter-{ver}-arm64.dmg`, `Biorouter-{ver}-x64.dmg`, `biorouter_{ver}_amd64.deb`, `Biorouter-{ver}-1.x86_64.rpm`, `Biorouter-win32-x64-{ver}.zip`, `Biorouter-Setup-{ver}.exe`; the 2 **CLI-only** Linux packages (no GUI) `biorouter-cli_{ver}_amd64.deb` and `biorouter-cli-{ver}-1.x86_64.rpm` (`biorouter` + `biorouterd` + the web interface at `/usr/share/biorouter/web`, built by `scripts/build-cli-linux-packages.sh` → `dist/cli/`, smoke-tested in clean Debian/Rocky containers); and the 3 **macOS auto-update** artifacts `Biorouter-darwin-arm64-{ver}.zip`, `Biorouter-darwin-x64-{ver}.zip`, and `latest-mac.yml`. The two darwin zips are the signed+notarized `maker-zip` app archives (Squirrel.Mac format, `Biorouter.app` at root); `latest-mac.yml` (generated by `ui/desktop/scripts/generate-update-manifests.js`, run from the `mac-manifest` phase, which `draft` invokes) lists both with base64 SHA-512 + size so `electron-updater` can do the in-app one-click "Restart & Update" on macOS — **without the zips + yml, clients 404 and drop to the assisted GitHub-download fallback**. electron-updater 6.x picks the arch by the `arm64`/`x64` token in the zip filename, so both clients share one manifest. Don't also upload the unversioned `Biorouter.zip` / `Biorouter_intel_mac.zip` from `out/<platform>/` — they're build intermediates, not release artifacts. ⚠ **Windows now ships a Squirrel installer** (`Biorouter-Setup-{ver}.exe`, from `maker-squirrel` in `forge.config.ts`), and the assisted updater downloads *that* in preference to the zip — running it over an existing install upgrades in place and keeps the shortcuts. The filename is agreed in two places that never import each other (`WINDOWS_SETUP_EXE` in `forge.config.ts`, the candidate list in `githubUpdater.ts`); `ui/desktop/src/utils/windowsInstallerAsset.test.ts` pins them together, because a drift there still builds and still uploads while the updater silently matches nothing. It is NOT electron-updater: that is the electron-builder/NSIS world, and this project packages with forge. Windows is still not a silent one-click restart — the user runs the installer — and the zip remains as a fallback for releases cut before the installer existed. Linux (deb/rpm) still has no in-place installer and keeps using the assisted-download fallback. See `docs/releases/auto-update-test-checklist.md`.
- **`verify` checks more than file existence**: alongside the 9 on-disk artifacts it runs `scripts/check-brand-consistency.sh` and `scripts/smoke-test-release-artifacts.sh` (whose `smoke_serve` installs the CLI package, runs `biorouter serve` and drives the whole browser contract), and fails the phase if any of them does. `just check-everything` runs the brand check too — it asserts `"productName": "Biorouter"` and the BR-monogram brand assets, which is why every packaged artifact name above is `Biorouter`, lowercase `r`.
- **Linux glibc baseline**: the linux backend is cross-compiled on `rust:1.92-bullseye` (glibc 2.31), NOT rolling `rust:latest` (now trixie, glibc 2.39, which yields binaries that fail to start on Debian 12 / Ubuntu 22.04 / RHEL-Rocky 9). The pin lives in `LINUX_RUST_IMG` in `scripts/release.sh`. ⚠ **This line used to say `cli-linux`'s smoke test catches a regression here. It cannot, and that was measured on 2026-08-20**: those containers are `debian:bookworm` (glibc 2.36) and `rockylinux:9` (glibc 2.34), so a floor raised from 2.31 to 2.34 passes every smoke test in the repo and breaks only on the user's older machine. What actually enforces it is `assert_glibc_floor` in `scripts/release.sh`, called from `cmd_linux-backend` — a symbol-table read against `GLIBC_MAX`, which also fails when it can read no symbol at all rather than passing vacuously. `linux-backend` `rm -rf`s the target dir first to force a from-scratch compile against the pinned glibc (cached objects keep stale symbol versions).
- ⚠ **A draft pins the commit the tag will get.** `draft` runs
  `gh release create v{ver} --draft --target "$RELEASE_SOURCE_SHA"`, and
  `require_remote_main_exact` sets that variable from `HEAD` only after asserting
  `HEAD` equals a freshly fetched `origin/main` — so the target is the exact commit
  the artifacts were built from, not whatever `main` happens to be. It used to be
  `--target main`, which recorded `targetCommitish` = whatever `main` was *then*.
  **No tag exists yet** — a draft shows as `untagged-…` — and `publish` creates the
  tag from that recorded target, not from today's `main`. Since 1.91.0 `publish`
  also reads `targetCommitish` back and refuses unless it equals the source commit,
  because the pin guaranteed it only by construction: a draft made any other way (a
  hand-run `gh release create`, or a script from before the pin) would have
  published a wrong tag with every other check passing. So a release that is drafted, then fixed,
  then **rebuilt and re-uploaded** ships artifacts from a commit its tag has
  never contained. Measured on v1.89.8: drafted 06:35 at `2889ad52`, published
  18:56 from artifacts built at `97140878` — 8 commits apart, and the gap held
  the provider credential fixes the release existed to deliver. Nothing catches
  it: `verify` compares the provenance `source_sha` against `HEAD`, which is the
  right check for the build and silent about the tag.
  ⚠ **Before publishing, check the draft's TARGET, not the tag** — `git
  ls-remote --tags` is empty for a draft and reads as a mismatch when nothing is
  wrong:
  ```bash
  gh release view v<ver> --json targetCommitish --jq .targetCommitish
  awk -F'\t' '$1=="source_sha"{print $2}' dist/release-build-<ver>.tsv
  ```
- **Publishing is two steps, and the gate between them is not optional.**
  - `scripts/release.sh draft <ver>` runs `mac-manifest`, asserts all 11 assets exist (dying on the first missing one), then `gh release create v{ver} --draft --target "$RELEASE_SOURCE_SHA" --title "Biorouter v{ver}" --notes-file docs/releases/notes/v{ver}.md <11 assets>`.
  - `scripts/release.sh publish <ver>` re-runs `verify`, refuses unless `v{ver}` already exists **as a draft** whose `targetCommitish` is the source commit, refuses unless `gh run list --workflow release-artifact-smoke.yml` shows a successful run titled `Release artifact smoke v{ver}`, and only then `gh release edit v{ver} --draft=false`.
  - So `all` stops at the draft and prints *"draft created; run the native Windows smoke workflow, then: scripts/release.sh publish {ver}"*. Hand-rolling a `gh release create` bypasses the Windows smoke gate — don't. Verify macOS with `xcrun stapler validate <app>` and `codesign -dv <app>` as well.
- **Release notes** live at `docs/releases/notes/v{ver}.md`, one file per version.

## Architecture

### Rust Workspace (`crates/`)

| Crate | Binary | Purpose |
|-------|--------|---------|
| `biorouter` | — | Core agent library: main agent loop, LLM providers, MCP extension manager, session/conversation state, workflow execution, scheduling |
| `biorouter-server` | `biorouterd` | Axum REST API + WebSocket server; routes in `src/routes/`; OpenAPI spec generated via utoipa |
| `biorouter-cli` | `biorouter` | Interactive CLI; subcommands in `src/commands/` |
| `biorouter-mcp` | — | Built-in MCP servers (Developer, Biorouter Copilot, Web & Documents, Memory, A2UI, Knowledge, Application Drafter, DataSQL, Files, Compute). Also hosts `active_work.rs`, which is *not* a server but the process-global registry of long-running work (background shell jobs + running subagents) that `GET /active_work` reads |
| `biorouter-sandbox` | — | Capability-scoped sandboxed execution (`docker.rs`, `seatbelt.rs`, `local.rs`, `environment.rs`, `shell_sandbox/`); a leaf crate with no engine deps |
| `biorouter-acp` | — | Agent Communication Protocol for multi-agent orchestration |
| `biorouter-bench` | — | Benchmarking harness |
| `biorouter-test` | — | Integration tests |

Only five of `biorouter-mcp`'s servers are spawnable as **subprocesses** via
`biorouter mcp <name>` — `a2ui`, `computercontroller`, `webdocuments`,
`developer`, `memory` (the `McpCommand` enum in `mcp_server_runner.rs`).
Use `biorouter mcp a2ui` for interactive answers and figures. The old
`autovisualiser` and `autovisualizer` spellings select that same server.
⚠ `computercontroller` is the **Biorouter Copilot** server: the extension key kept its
legacy spelling so existing `config.yaml` entries and per-chat tool overrides keep
working, and only the display name changed. The web, document and cache tools that
used to live under that key — `web_scrape`, `xlsx_tool`, `docx_tool`, `pdf_tool`,
`cache` — moved to `webdocuments`, so a `computercontroller__docx_tool` written
anywhere now names nothing. Three shipped office skills did exactly that.
`agent_drafter` (as `appcontrol`), `datasql`, `files_server` and `compute_server`
are injected **in-process** by `configure_agent` in `routes/apps.rs` via
`add_inprocess_server`, and have no subprocess name; their absence from that enum
is not dead code.

### Core Agent Library (`crates/biorouter/src/`)

- **`agents/agent.rs`** — Main agent loop: LLM interaction, tool dispatch, context management
- **`agents/extension_manager.rs`** — MCP extension lifecycle and tool registration
- **`providers/`** — 45+ provider modules (Anthropic, OpenAI, Azure, AWS Bedrock, Databricks, Ollama, etc.); `factory.rs` creates providers, `base.rs` defines the abstract interface
- **`session/`** — Session persistence (SQLite via sqlx)
  - ⚠ **`sessions.updated_at` is ACTIVITY, and opening a chat is not activity (R-30).**
    Everything sorted by activity reads it: the sidebar's Last activity, History's date
    buckets, `GET /sessions`, `biorouter session list` and `--resume` with no id. A door
    that opens a chat runs its setup inside `session::activity::opening`, and a
    machine-wide sweep (uninstalling an extension prunes every saved roster) inside
    `session::activity::housekeeping`, the same task-local scope under a second name
    (`session/activity.rs`). Inside it, and only there, four **setup** writes leave
    `updated_at` alone: the provider bind (`bind_provider_if_allowed`), the
    extension-data write, a `SessionUpdateBuilder::apply` that sets `extension_data`
    and nothing else, and the empty-chat working-directory write. A message, a turn's
    token accounting, a rewrite or truncation and a rename stamp whether or not they run
    inside a scope, and outside one every write stamps, so a forgotten scope costs a chat
    that jumps on open (the old bug), never one that stays put while a turn runs. The
    provider bind also stamps only when the provider or `model_name` differs from what
    the row records, at every door. What counts as activity is coordinator ruling 16: a
    message or turn, a rename, an explicit switch to a different model, a composer
    extension or skill toggle, `workspace_set_tools` aimed at the chat, a Crew grant on
    it, a change to its own usage limit (`usage_limit::set_for_session`), a change to its monitors (D-3, 2026-11-10; `saving_a_chats_monitors_is_activity`). ⚠ The scope does not follow a `tokio::spawn`, so a door awaits its setup writes
    inline, and `only_the_opening_and_housekeeping_doors_enter_a_scope` counts every door
    that enters one (six files, measured 2026-10-11): wrapping a deliberate change in a
    scope fails that census rather than quietly freezing a chat. The renderer shows a
    person's own rename at once: the name channel carries `activityAt`, which raises the
    row (`laterActivity` in `utils/sessionNameSync.ts`), and the sidebar releases its
    pointer hold for that one move. Full list of doors and tests:
    [`docs/desktop-ui/sidebar-chat-list.md`](docs/desktop-ui/sidebar-chat-list.md)
    ("What moves a chat").
- **`workflow/`** — Workflow definition (YAML/JSON), Jinja-style templating (minijinja), and execution
- **`context_mgmt/`** — Token counting (tiktoken-rs) and context window pruning
- **`security/`** — Permission modes, `.biorouterignore` handling
- **`privacy/`** — Privacy tiers (issue #56): the capability/classification lattices, the eight enforcement gates, declassification, the master switch, and institutional affiliation. See the section below.
- **`scheduler.rs`** — Cron-based job scheduling (tokio-cron-scheduler)
- **`knowledge/`** — Personal knowledge base: storage, git history, file
  conversion (HTML/PDF/DOCX/CSV), credibility classification
  (Crossref/OpenAlex), graph derivation, **macros (ingest / query / lint)
  backed by a bounded sub-agent loop**, BM25 search, per-KB concurrency
  mutex, and an active-KB state for session-scoped tool defaulting. The
  shared service backs the `knowledge` MCP extension and HTTP routes under
  `/knowledge/*` via `biorouter-server` (with SSE-streamed macros and
  `.brkb` export/import). (Module lives in `biorouter-mcp`; re-exported as
  `biorouter::knowledge`.)

  Note: the macros (`ingest`, `query`, `lint`) and the agentic credibility
  fallback take a `Box<dyn Completer>` argument rather than a `Provider`
  directly, to avoid a circular dependency on `biorouter`. The HTTP routes
  wrap a real `biorouter::providers::Provider` in a `ProviderCompleter`
  adapter (`crates/biorouter/src/knowledge/provider_completer.rs`).

### Frontend (`ui/desktop/src/`)

- **`main.ts`** — Electron main process: spawns `biorouterd`, manages windows, IPC
- **`preload.ts`** — IPC bridge between renderer and main process
- **`api/`** — TypeScript API client auto-generated from OpenAPI spec (do not hand-edit)
- **`components/`** — 75+ modular React UI components
- **`contexts/`** — React Context for global state
- **`workflow/`** — Workflow builder UI
- **`components/knowledge/`**: the Knowledge route, under the sidebar's
  Components disclosure (between Skills and Applications). Provides KB selector
  with cmd-K-style palette, ingest panel (dropzone / paste text with URL extraction / staged
  list), and live SSE-streamed digestion progress via `useIngestStream`.

### Privacy tiers (issue #56)

A conversation that has touched a **private** model or a **private** data source may never reach a
model hosted outside the user's institution. Design + status:
[`docs/security/privacy-tiers.md`](docs/security/privacy-tiers.md) — **read its "What shipped, and
what did not" section first**; the rest of that document is the design, not the running system.

- **Two lattices, one crossing.** `ProviderTier` is CAPABILITY (what a session may *do*; a pure
  function of the provider bound right now, reduced with `least` over a restored lead/worker pair,
  never stored).
  `SessionClassification` is CLASSIFICATION (how sensitive the contents are; reduced with `max` over
  time, stored in `sessions.privacy_tier`, a **permanent ratchet**). They do not interconvert —
  `privacy::floor` is the only crossing and a repo-grep test asserts its caller count. Invariant:
  `capability(S) >= classification(S)`.
- **A chat's decision models count toward its capability (DR-33).** `capability = least(bound
  provider, standing decision names, a spawn's ceiling)`, public names counted only while the chat
  is classified Public **and** holds the `public_basis.v1` a person's confirmed save wrote on an
  empty or declassified chat (`privacy/decision_axes.rs`; `SessionManager::write_public_basis` is
  its one writer). It reaches every gate through the `DecisionBoundProvider` that
  `Agent::install_bound_provider`, the slot's one production writer, puts in the session's slot
  (`providers/decision_bound.rs`). Readers that ask "what model is this chat bound to" (save
  checks, DR-16, Gate A's incoming side, spawn's R4) use `Agent::bound_model_tier()`, never the
  slot's `tier()`. Gate H is unchanged and is what keeps a stale value leak free; never relax it,
  and never compute the fold outside the sites `DECISION_AXES_SITES` counts. No agent door may move
  a tier this way, and a keyless daemon refuses it without `serve --allow-public-decision-models`
  (SD-16). ⚠ A basis never outlives a turn run with the master switch off: Gate B clears it first
  (`retire_public_basis_for_unenforced_turn`), so re-enabling ratchets such a chat by its model.
- **Eight gates.** A — bind (`Agent::update_provider`; the HTTP route's half, DR-16's raise
  check, is `routes::agent::bind_chat_provider`, handed a `BindStanding` that only
  `BindStanding::from_headers` makes, from the route's own header reads, or
  `BindStanding::from_approved_card` from a `ProvenApproval` for Model setup's `switch_chat`
  card, called only by `bind_chat_from_approved_card`). B — turn (top of
  `Agent::reply`; repair-first, and where the ratchet fires). C — dispatch
  (`ExtensionManager::dispatch_tool_call`, the one choke point every tool call passes through, plus
  its resource/prompt siblings). D — `chatrecall` SEARCH (a SQL predicate in both builders) and
  LOAD. E — discovery (`filter_tools`). F — the two extension channels that are not tool calls.
  G — cross-session conversation ingest. H — the alternate-provider construction sites.
- **`CallCapability` is sampled once per call and threaded.** A gate on a tool-call path must ask
  `cap.enforced()` / `cap.tier()`, **never** re-read `privacy_tiers_enabled()` — a second read is
  the race the type exists to close. Gates that are not on a tool-call path (bind, turn, spawn,
  search, route) read the flag directly.
- **A spawn never changes the tier** (`subagent_tool.rs`): public parent → private child is refused,
  private parent → public child is refused, and a public child silently *drops* private or
  cross-institution extensions with a note back to the parent rather than failing the spawn.
- **Knowledge bases ratchet too.** A base takes the tier of the most sensitive session that wrote to
  it (four write choke points), is refused to a public caller at the read choke points, and a
  refusal names what it refused. `biorouter-mcp/src/knowledge/tier*.rs`.
- **Holding the daemon secret does not make a caller the user.** That was the premise behind
  leaving the `/knowledge/*` read routes, `GET /sessions` and `DELETE /sessions/{id}` ungated. A
  public chat's shell recovers the secret with `ps eww`, and QA used it to read a private base and
  delete a private chat (H2/M1/M2/F0, 2026-09-10). Every HTTP route that names a chat or a
  knowledge base now asks `routes::session_reach`'s one decision: a private target needs the
  user-action proof or a stated private capability. The rules that follow:
  - A route that names one chat calls `session_reach`, and refuses with its exact plain text.
  - Listings filter through `HttpCaller::lists_session`.
  - Running work is the same rule reached through the row's chat. `GET /active_work` filters
    through `HttpCaller::lists_work`, and its cancel asks `work_reach` before anything stops. A
    row that names no chat is treated as a private chat's, so a registrant that knows its chat must
    set `ActiveWorkItem::session_id`. The shell's rows take it from the `_meta` session id.
  - A schedule is gated on its WORK, through `schedule_reach`: every write (create, run now,
    pause, resume, re-time, delete, and `POST /workflows/schedule`) is refused to an unproven
    public caller when a chat the schedule names is private, or when the model its runs bind is —
    resolved by `scheduler::scheduled_run_provider_name`, the run's own resolution. Public work
    stays open. ⚠ The daemon follows `schedule.json`, so the file is not a boundary.
    ⚠ **Write-time gating alone is not enough: a run re-resolves its model when it starts.** Each
    arming door (create, re-time, resume, `/workflows/schedule`) records its caller's standing
    through the scheduler's `_armed` methods (`ScheduledJob::armed_with_private_reach`), and
    `execute_job` refuses a private model on a public-only record (`scheduled_run_refusal`).
    Without it, deleting a public creator chat moved a secret-only caller's schedule onto the
    private default. ⚠ **And on NO record, when the private default stands in for a creator chat
    that is gone** (`RunModelSource::DefaultInPlaceOfCreator`): `/loop`, `/schedule` and
    `manage_schedule` jobs record `true` only from a private chat, so a public chat's schedule
    needed no arming request at all — one secret-only `DELETE /sessions/<creator>` (QA, 2026-09-14).
    Never record `false` from a chat: a person who later moves that chat private would be refused.
    The trait's `_armed` defaults DROP the standing — only for test doubles.
    Renderer schedule writes go through `ui/desktop/src/schedule.ts` alone; a source guard in
    `schedule.userProof.test.ts` fails on any other importer of a generated schedule function.
    ⚠ **The `/schedule` and `/loop` verbs are a second door** (a public chat takes `/reply` from any
    secret holder, and `execute_command` runs before the model): they ask `slash_verb_reaches` on
    ONE sampled `CallCapability` — a private chat manages anything, any other chat only work
    `scheduler::schedule_work` calls public. That one function is also what `schedule_reach` asks;
    never re-spell "private work" at a door. A refused tick is a `ScheduledRunRefused` and gives
    its `max_runs` firing back; `/schedule run` asks `scheduled_run_preflight` before requesting
    a background run and acknowledges the request without claiming execution has started.
  - **A restore binds a chat's FIRST model** when its row names none: `restart`,
    `update_working_dir` and a workspace turn into a cold chat go through
    `Agent::restore_provider_from_session(session, DefaultBind)`, and the door computes the
    standing with `routes::agent::RestoreStanding` (= `new_chat_bind_decision` on a private
    default: proof on a keyed daemon, SD-12 on a keyless one) and asks `refuse_before_restoring`
    before it changes anything. Ungated, a secret-only restart wrote `versa_azure` onto a public
    chat and made the `(None, CreatorChat)` run-time cell trust a bind no person made (QA,
    2026-09-14).
  - `GET /sessions/changes` shows a change only through `lists_session` — on the tier it was
    recorded with AND the chat's row as it is now (`visible_changes`) — observes only those rows,
    and a withheld change must never answer a poll early — a poll that returns when a private row
    moves times it.
  - Every `/knowledge/bases/{id}` route sits in `knowledge::router`'s `base_routes`, behind
    `gate_knowledge_base`. Put any new `{id}` route there.
  - ⚠ **The renderer must send `userActionHeaders()` on every such call.** A missing proof is not an
    error: private rows silently vanish, and the Knowledge view's prune effects then read them as
    deleted.
  - A `biorouter serve` browser gets its operator's tier on listings and knowledge bases only
    (SD-10).
  - The wiring census (`crates/biorouter/tests/privacy_guard_wiring.rs`) counts every call site.
- **Affiliation is a third axis** (DR-26, plan Phase 6): tier asks *how sensitive*, affiliation asks
  *whose*. HIPAA compliance does not transfer between institutions, so a UCSF model reaching another
  institution's private connector is warned/refused even though both endpoints are Private.
- **The master switch** lives in its own record beside `config.yaml`, **not in it** and **not in an
  env var** — the agent has `developer__shell`, so a switch it can edit is not a switch. Loaded once
  per process; a load error resolves to ON. ⚠ The record is still agent-writable (DR-17), so an OFF
  answer is **announced, never prevented**: one `WARN` at load, `BIOROUTER_PRIVACY_TIERS_RECORD` on
  `/config` (served from memory), and `PrivacyTiersOffNote` above every composer. Each door stamps
  the record with the value it wrote; OFF with no matching stamp reads *turned off outside the app*.
  The stamp is forgeable — a signal, not a barrier; see `privacy/master_switch.rs` and §10.6.
- **Lineage is NOT a boundary; the tier is the only one.** `may_write` ⇔ `may_read` ⇔ `VIS`, so an
  agent may inject a prompt into any conversation it can see — a child, a sibling, an unrelated
  chat. R6's old "steer what you spawned, read everything else" rule is retired and
  `Lineage`/`lineage_of` are deleted. Two *other* one-hop rules survive and are constantly
  confused with it: `McpMeta::workspace_child_scope_only` (which confines an auto-injected
  supervision grant's read/close/watch to direct children) and the flat refusal of every
  `workspace_*` tool to a `SessionType::SubAgent`. A private→public write raises a
  **first-crossing approval showing the payload**, once per (caller, target) pair, in every
  permission mode — `agents/workspace_inspector.rs` asks, `privacy/crossing.rs` remembers,
  `handle_send_prompt`/`handle_set_tools` record only once the write lands.
- **Known gaps, do not assume otherwise.** The general filesystem read-deny (§9.5, DR-14) is
  DEFERRED — a public chat with a shell still reads ordinary files, which is why the
  non-private-model disclosure ships. ⚠ This bullet also claimed §7's cross-session matrix was
  "written but wired to nothing" and that `workspace_read_conversation` checked only
  `session_type == Hidden`; **both were already false** — the read gate is
  `visibility::refuse_unless_readable` and the write gate composes it with `may_write`. Grep the
  symbol rather than trusting a summary, including this one.
- **Tests:** `cargo test -p biorouter --lib privacy::` and
  `cargo test -p biorouter-mcp --lib knowledge::tier`, plus six integration binaries that are
  **spread across three crates** — `-p biorouter`: `--test privacy_toggle`,
  `--test privacy_capability`, `--test privacy_disclosure_toggle`,
  `--test privacy_public_basis_switch`; `-p biorouter-server`:
  `--test privacy_toggle_config`; `-p biorouter-mcp`: `--test privacy_toggle_export`. Naming any of
  the last two under `-p biorouter` fails with "no test target named …", because the master switch
  is exercised where each surface lives rather than from one crate. Several enforcement points are
  held in place by repo-grep assertions — if you add a second call site for `raise_privacy`, `floor`
  or `.call_tool(`, a test will tell you, and the right fix is usually not to update the count.

### Secret guard (BR-23, rebuilt for QA-C H1)

The always-on floor that keeps credential files (`~/.aws/credentials`, SSH private keys,
`secrets.yaml`, `.env`) away from the model in every chat, mode and tier. Reference:
[`docs/security/secret-guard.md`](docs/security/secret-guard.md).

- **Arguments are judged after resolution, never as raw tokens.** `crates/biorouter-mcp/src/secret_guard/`
  (`lex` → `expand` → `resolve`) reads a command the way the shell will — `~`, `$VAR`, globs
  against the real directory, `cd`/`pushd`, nested `sh -c`/`eval`/here-documents, symlinks,
  case folded — and is shared by the dispatch scan (`secret_guard_denial`), `developer__shell`
  (`validate_shell_command`, resolved from the directory the command really runs in).
- ⚠ **Fail closed: a match is a refusal whether or not the file exists.** The old `exists()` gate
  was asked of the *unexpanded* token, which is exactly how `cat ~/.aws/credentials` reached a
  public model. Do not restore it to quiet a false positive — the refusal message and a
  `.biorouterignore` negation are the escape hatch.
- **Output is scanned too.** `guardrails/secret_output.rs` withholds private keys, AWS keys and
  provider-store values from every tool result and error inside `dispatch_tool_call`'s future —
  the one place the coding-agent bridge's results pass (they skip `guard_tool_result`).
- **Tests:** `cargo test -p biorouter-mcp --lib -- secret_guard h1_` and
  `cargo test -p biorouter --lib -- secret_output extension_manager`. The H1 tables use a fake
  HOME; never point a test at the operator's real `~/.aws`, `~/.ssh` or `~/.config/biorouter`.

### Knowledge feature

The Knowledge feature (built across Plans 1-6 in `docs/history/knowledge-base-buildout/*`) provides personal, LLM-maintained knowledge bases backed by markdown trees + git history.

- **Backend module:** `crates/biorouter-mcp/src/knowledge/` (types, store, git, graph, credibility, convert/, macros/, subagent/loop_, MCP server).
- **HTTP routes:** `crates/biorouter-server/src/routes/knowledge.rs` covers `/knowledge/bases`, `/ingest` (SSE), `/graph`, `/history`, `/preview`, `/restore`, `/page`, `/active`, `/export`, `/import`.
- **Frontend:** `ui/desktop/src/components/knowledge/` (view shell, KB selector, ingest panel, force-graph + change-log drawer). There is no chat-side KB chip any more: a chat's knowledge bases are the Knowledge list of the composer's `+` popover (`KnowledgePanel` and `useKnowledgePicker` in `ui/desktop/src/components/bottom_menu/BottomMenuKnowledgeSelection.tsx`, mounted by `composer/ComposerPlusMenu.tsx`; see "Desktop shell geometry").
- **Storage layout:** `~/.config/biorouter/knowledge/<kb-id>/` with `raw/`, `knowledge/`, `index.md`, `log.md`, `schema.md`, and a hidden `.git/`.
- **One axis, one pointer.** A session's knowledge bases are the *visible* set — everything not in `.hidden-kbs` (machine-wide) or `.hidden-kb-sessions/<sha256(session_id)>` (per session; an empty `[]` means "hide nothing", not "inherit"). KB-less search spans this set with per-hit `kb_id` attribution. Its **primary** is the write target, default single-base read target and Knowledge view's subject. Soul is the product default when the user has expressed no preference. A missing `.active-kb` / `.active-kb-sessions/<digest>` inherits; a bare id pins a choice; a blank file explicitly chooses no primary and must not fall back to Soul. KB-less writes with that explicit no-primary state fail with the candidate list. The primary must remain visible; the daemon repairs selection when its base is hidden or deleted — and the two repairs differ (D2): hiding *promotes* to the first remaining base, deleting *clears* every pointer that named the base to that explicit blank, and a chat that only inherited the pointer is left inheriting. A blank `.active-kb` after a delete is the repair, not its absence. ⚠ The renderer adopts these repairs by re-reading; it never writes one (no `clear_primary` after a delete, no prune against its own base list), and every selection read from the desktop carries `userActionHeaders()`, because the gate refuses a private chat's selection without it. `kb_set_active` changes the primary without narrowing search. Set-only edits send neither `primary_kb` nor `clear_primary`; see [`docs/knowledge-base/multi-kb-implementation-plan.md`](docs/knowledge-base/multi-kb-implementation-plan.md).
- **Sub-agent loop:** `crates/biorouter-mcp/src/knowledge/subagent/loop_.rs` drives ingest / query / lint macros. Mutating tools accept an optional `txn` so a macro's tool calls commit as one logical change.

When working on the Knowledge feature:
- Run `cargo test -p biorouter-mcp --lib knowledge::` and `cargo test -p biorouter-server --test knowledge_routes` for backend changes. A count written here must be *measured*, not approximate — a stale figure is worse than none, because a "pre + N" assertion against it reads a shortfall as a pass. The `knowledge::` figure carried here had drifted, so it was deleted rather than guessed: measure it in your own run. The `knowledge_routes` figure that used to sit here had drifted the same way (it read 38 against a suite of 58) and is gone for the same reason. The ingest stream's terminal-frame contract lives in its own binary, `cargo test -p biorouter-server --test knowledge_ingest_stream` (1 test), because it sets `BIOROUTER_KNOWLEDGE_TEST_MODE` and would race the un-mocked provider tests next door.
- After touching `routes/knowledge.rs`, regenerate the TS client with `just generate-openapi && cd ui/desktop && npm run generate-api`.
- Graph derivation lives in `graph.rs` and depends on the sub-agent emitting `[[knowledge-link]]` markers in page bodies; the default `schema_default.md` reinforces this. If a graph has nodes but no edges, the underlying pages likely lack `[[…]]` cross-references.

**The Open Knowledge Format (OKF), and BioOKF as a strict profile.** A knowledge
base now declares a `format` in its `manifest.yaml`: the informal LLM-wiki page
shape it always had, OKF v0.2 (`crates/biorouter-mcp/src/knowledge/okf/`), or
BioOKF v0.5 (`.../knowledge/biookf/`) — a *strict* biomedical profile with a
controlled vocabulary, typed domain/range constraints and its own lint. Only the
latter two can be **created** (`KbFormatChooser.tsx`; `POST /knowledge/bases`
with `format: "legacy"` is refused, and names the two that work). `legacy` is a
state a base is *found* in, never one it is put into — and it is not a migration
the user is dragged through: **a legacy manifest keeps working**, the
`format` key it gains on re-save is inert, and the migration ladder runs for a
base that has none of the stage-3 keys rather than skipping it
(`knowledge/manifest.rs` pins all three in tests). Design, decision records and
the live progress tracker: [`docs/knowledge-base/okf-migration/`](docs/knowledge-base/okf-migration/README.md).

- **Links are typed now, and the old grammar still parses.** `knowledge/links.rs`
  reads both the legacy `[[bare-slug]]` and OKF's typed edge, so the same page
  yields edges under either format. ⚠ **A reader that only understands the
  bracket grammar silently produces a graph with nodes and no edges** — that was
  a real bug in lint, and the shape it takes is exactly the "nodes but no edges"
  symptom the line above blames on missing cross-references. Check which grammar
  the reader handles before concluding the pages are at fault.
- **Two bases can be merged** (`knowledge/merge.rs`), and the merge is a write
  choke point, so the tier ratchet in `knowledge/tier*.rs` applies: the result
  takes the more sensitive of the two.
- **Lint is reachable from a chat**, not only from the Knowledge view, and a
  *private* model may run a read-only lint on its own private base — the
  read-only qualifier is what makes that safe, so do not generalise it to the
  mutating macros.

### Llama Server (bundled llama.cpp local models)

The "Llama Server" provider (`llamacpp`) gives zero-setup local models: the
desktop app bundles a pinned llama.cpp `llama-server` binary and manages it as
a sidecar process. It is ranked first among Local Models (before Ollama), and
Local ranks before Institutional/Commercial everywhere (GUI onboarding,
settings provider grid, `biorouter configure`). Why the catalog, the window
and the request policy look the way they do: a 2026-10 report that local models
"kept returning JSON instead of doing the task" traced to a prompt cut to ~2k
tokens (see the Ollama block below), and once a model saw the whole ~31-40k-token
prompt both catalog models made structured tool calls reliably.

- **Catalog: exactly two models** (`MODEL_CATALOG` in
  `crates/biorouter/src/providers/llamacpp.rs`): `qwen3.8-27b` — Qwen3.8 27B,
  `ggml-org/Qwen3.8-27B-GGUF:Q4_K_M` (the llama.cpp project's own conversion;
  Qwen publishes no GGUF), 19 GB, **the default on every memory tier** — and
  `gemma4-31b` — Gemma 4 31B, Google's own QAT `google/gemma-4-31B-it-qat-q4_0-gguf:Q4_0`,
  18 GB. Both dense, 262k native window, 32 GiB minimum / 48 GiB recommended.
  Each entry pins its GGUF file name, byte size and SHA-256 (Gemma 4 read
  2026-10-09, Qwen3.8 refreshed 2026-12-06 to ggml-org's 2026-12-01 upload;
  see the hash check below), its
  Ollama tags (the bare manifest-list tag plus the GGUF-only
  `qwen3.8:27b-q4_K_M` / `gemma4:31b-it-q4_K_M`), its thinking control, vendor
  sampling and `--spec-type`. Unlisted models are still accepted as raw
  `owner/repo:QUANT` HF specs (strictly validated). ⚠ This block described a
  Gemma 4/Qwen3.6 catalog defaulting to `gemma4-12b`/E4B until 2026-10-10, and
  a Qwen3.5 one before that — read `MODEL_CATALOG` rather than trusting a summary.
- **Retired names still resolve, two different ways** (`RETIRED_MODELS`:
  `gemma4`, `gemma4-e2b`, `gemma4-12b`, `gemma4-26b`, `qwen3.6`, `qwen3.6-27b`
  and the v1.85 `qwen3.5-*` / `gemma-4-*` names). For **chat**
  (`chat_model_name` / `resolve_chat_model_source`: configs, sessions,
  workflows, the `/llamacpp/ensure|warmup` routes, `biorouter models local pull`)
  a retired name runs `qwen3.8-27b`, logged once per name. For **cache
  deletion** (`resolve_model_source`: `/llamacpp/delete`, `models local rm`) it
  keeps its OWN former spec, so deleting `gemma4` frees E4B's files, not Qwen's.
  On `LLAMACPP_EXTERNAL_HOST` a name passes through verbatim — that server is
  someone else's and may route on it.
- **Sidecar manager:** `crates/biorouter/src/providers/llamacpp_sidecar.rs` —
  binary discovery (`BIOROUTER_LLAMACPP_BIN` → `<exe dir>/llamacpp/` → dev
  repo path → PATH), `/health` readiness, status snapshots, restart on model
  switch. **Launch order** (`launch_source_in_dir`): the catalog's HF file
  already in the cache, started with `-m` so a launch needs no network (checked
  against its pinned SHA-256, below); then the GGUF
  `image.model` layer of an Ollama pull (GGUF magic checked, manifest lists
  followed — an Apple Silicon pull of the bare tag is MLX safetensors, which is
  not loadable and counts as not downloaded); only then `-hf`, which downloads
  into the Ollama model store (`LLAMA_CACHE` = `OLLAMA_MODELS` or
  `~/.ollama/models`). A catalog model's `-hf` also passes `--hf-file` with
  the pinned file name: from b12977 llama.cpp matches the quant tag only as a
  whole token (#31620), so `:Q4_0` alone no longer finds Gemma 4's
  `gemma-4-31B_q4_0-it.gguf`. A raw spec still relies on the tag search.
  Port 11543, q8_0 KV cache.
- **The hash check** (`llamacpp_verify.rs`, record `<data>/llamacpp/verified.json`):
  every file a launch uses is hashed once and recorded with its size, mtime,
  SHA-256 and origin (`downloaded` by Biorouter, or `found` on disk before the
  record existed); a later launch trusts the record while size and mtime hold.
  A `downloaded` file that does not match its pin is REFUSED with a sentence
  naming it and **Download again**; a chat model's `-hf` download is hashed
  once the server answers, before `wait_ready` hands it to anyone, and that
  server is stopped on a mismatch. A chat model file that was `found` keeps
  working while it is hashed once in the background, and a mismatch is a
  warning on its Models page row (`file_warning` on `/llamacpp/status`), never a
  refusal, so a person's chats never stop without notice. An Ollama blob is
  checked against the digest in its own file name, never the HF pin.
- **Local decision models: a second instance** (`llamacpp_decision_server.rs`,
  `SidecarKind::Decision`, port 11544, its own `<pid>.decision.key` and
  `.decision.pid`, reaped with the chat one). It serves `DECISION_MODEL_CATALOG`:
  `clef-flash-9b` (Clef-Flash 9B, 7.4 GB) and `clef-27b` (Clef 27B, 20.2 GB),
  `ggml-org` conversions pinned BY COMMIT with model + `--mmproj` projector, both
  read images (at most 4 data URLs of 4 MiB each, 1,024 tokens each in the
  window estimate; estimates until live run L17). Window 16,384 = batch =
  micro-batch (a decision prompt must fit one micro-batch), `--parallel 1`.
  It ignores `LLAMACPP_EXTERNAL_HOST` and `LLAMACPP_EXTRA_ARGS`, so provider
  `llamacpp_decision` is Private and local from metadata alone. ⚠ It is added
  wherever code matches `ollama_decision` by name; the pairing census
  `every_decision_provider_id_is_matched_where_ollama_decision_is` (in
  `providers/decision/llama_server.rs`) lists the Ollama-only files with their
  reasons. The chat path refuses a decision name or repository
  (`resolve_chat_model_source`), and a raw spec that loads as a decision model
  is stopped. Installs go through `POST /decisions/models/install` (each entry
  has a `runtime`), `biorouter models decision pull clef-flash-9b`, or the
  Models page; `/llamacpp/delete` frees a Clef model's files. Timeouts (Clef 27B
  120 s / first call 600 s, Clef-Flash 60 s / 300 s) are estimates until L21.
  Live runs L16, L17 and L21: `--test llamacpp_decision_live -- --ignored`;
  L18 to L20 by hand from the Llama Server QA checklist.
- **Context window:** `default_context_size()` is 128k at ≥48 GiB of
  GPU-addressable memory (unified memory on Apple Silicon, VRAM on a discrete
  GPU, system RAM on a CPU-only machine), else 64k. **There is no 32k tier**:
  Biorouter's instructions plus tool schemas alone are ~31-40k tokens, so a 32k
  window failed the first request of every chat. The out-of-memory step-down
  stops at 64k (`next_lower_auto_context_size`) and then reports "not enough
  memory" rather than starting a server that cannot answer. It is **not**
  `--ctx-size 0` (a 262k KV cache is slow-to-impossible on a laptop).
  `LLAMACPP_CONTEXT_SIZE` pins it (`0` = auto); the window the server really
  allocated is read back from `/props`, and `from_env` clamps the reported
  window to the server's before the first request.
- **One request at a time:** `--parallel 1` (`LLAMACPP_PARALLEL` overrides).
  llama-server's default 4 slots share one KV cache, and two concurrent
  bootstrap-sized requests in a 64k window both failed (b9611). A request holds
  a `SidecarLease` — the switch read lock plus one permit per server slot — so a
  second request waits in-process instead of on a silent socket that the idle
  timeout would cut, and a model switch waits for in-flight leases. A streamed
  reply releases its lease when generation ends, never across a tool approval.
  ⚠ The collision needs llama-server's DEFAULT slots (`--parallel` auto, one
  unified cache); an explicit `--parallel N` splits the window N ways instead
  (b11429: `n_ctx_slot = 16384` at 64k/4), which fails a large prompt up front
  as `exceed_context_size_error`. So it now reaches Biorouter from an
  `LLAMACPP_EXTERNAL_HOST` server started with defaults, and once a stream has
  started it arrives as an in-stream `{"error":…}` frame, not a 500. Both forms
  map to the same retryable `ServerError` (`LLAMA_SERVER_CACHE_FULL` in
  `providers/utils.rs`), as does every other in-stream code-500 `server_error`
  frame (`IN_STREAM_SERVER_FAULT`, its text withheld, and never the
  "Compute error." marker that discards a GPU backend); the in-stream one used to read "Provider reported an
  error while streaming" plus "Retrying will not help", which is how v1.92.1's
  default-slot sidecar showed it (#401, measured on b9611 and b11429).
- **Security:** a fresh random API key per launch, written 0600 to
  `<data>/llamacpp/run/<pid>.key` and passed with `--api-key-file` after the
  extra args; the provider sends it as Bearer and `/health` stays public (the
  loopback bind alone let any web page drive the model, since llama-server
  reflects any `Origin`). `--no-slots`, `--no-ui`, and the loopback
  `--host`/`--port` re-asserted last. `LLAMACPP_EXTRA_ARGS` is an **allowlist**
  (`ALLOWED_EXTRA_FLAGS`, plus `--spec-*` minus the draft-model/download flags),
  matched the way llama.cpp parses (`_` → `-` in `--` flags, `--flag=value`
  split, argument arity and value-token shape checked); it replaced a blocklist
  that missed `--tools`. Missing or flag-shaped required values are rejected,
  and `--flash-attn` values get an enum check. Most numeric and range constraints
  remain for llama-server to validate.
  The child's environment loses every `LLAMA_*` variable and HF token; only
  `LLAMACPP_HF_TOKEN` reaches it, as `HF_TOKEN`.
- **Requests:** streamed requests to the managed sidecar send
  `return_progress: true`, so a cold prefill's `prompt_progress` frames keep the
  idle timer fed. `LLAMACPP_TIMEOUT` is an IDLE bound — `0`, the declared
  default, means 600 s, or 3600 s on a CPU-only machine — and a timeout is never
  retried (`TimeoutRetry::GiveUp`). A request with no `max_tokens` gets 16384
  (32768 with thinking); vendor sampling is filled in unless the caller set it.
  Replies, streamed and blocking, pass through the same guarded text recovery
  and argument normalisation as Ollama's (see the Ollama block's tool-call
  bullet).
- **Thinking:** the server starts with `--reasoning off` (`on` with
  `LLAMACPP_ENABLE_THINKING=true`), but every Biorouter request states it in
  `chat_template_kwargs.enable_thinking`, which overrides the flag both ways on
  b11429: Quick off, Normal follows `LLAMACPP_ENABLE_THINKING`, Deep on. Qwen3.8
  also gets `reasoning_effort` `medium` (Normal) or `xhigh` (Deep) — **never
  `high`**, which its template rejects with HTTP 500; sending no level is
  byte-identical to `xhigh`, so Normal and Deep would not differ. Warm-up and
  titles use `complete_without_thinking`. llama-server's reasoning streams in
  250 ms batches, but the agent holds them and shows one Thinking block per
  phase when the phase ends (`reply_parts::HeldThinking`), because no client
  merges live thinking yet. The desktop does not render Thinking blocks at all;
  the CLI prints them only with `BIOROUTER_CLI_SHOW_THINKING`.
- **Suitability** (`/llamacpp/status`, per model): `suitable`,
  `above_recommendation`, `below_minimum` (under 32 GiB — still offered with a
  warning, because there is no smaller model), `cpu_only` (an Intel Mac, whose
  x64 build has no Metal, and the bundled Linux CPU build; budgeted by system
  RAM and never "recommended") and `unknown_resources`.
- **Speed** (measured 2026-10-10, M4 Max, b11429, 128k window, q8_0 KV, thinking
  off, GPU uncontended): Qwen3.8 27B prefilled a cold ~31k-token prompt in
  156 s (~197 tok/s), wrote free text at 18.3 tok/s and rewrote a file at
  37.0 tok/s; Gemma 4 31B took 238 s for ~32k tokens (~136 tok/s), 16.9 and
  37.8 tok/s. These are cold-prefill timings without a reusable prompt cache;
  a shared cached prefix can shorten the wait in later chats.
  `--spec-type ngram-simple` (self-speculative decoding: no draft model, no
  download, no extra VRAM) is each catalog model's own default, re-measured on
  b11429 because Qwen3.8's linear attention and Gemma 4's sliding window force
  checkpoint-based speculation: paired against `none` (contended, so only the
  ratios count) it is 2-4x faster on file rewrites and 4-10% slower on free
  text. `LLAMACPP_SPEC_TYPE=none` disables it. The older 79.7 → 354.4 tok/s
  figure was Gemma 4 E4B on b9611.
  **Self-heal:** ordered retries on a dead child (drop optional flags after an
  argv error → step down the auto context after an OOM → Hugging Face fallback
  / resume a partial download). While any of them is deciding, `status()`
  reports `Starting`, **not** `Error` — a terminal status there made the GUI's
  1500 ms poller abort startups that were about to recover. A GPU compute
  backend that fails mid-request (Metal out of memory: every later request 500s
  while `/health` stays green) is discarded (`discard_failed_backend`) so the
  next request starts a fresh server.
  **Orphan reaping:** statics never drop, so `kill_on_drop` cannot cover
  process exit; spawns are recorded in `<data>/llamacpp/run/<ppid>.pid` and
  the next `ensure()` in any Biorouter process kills children of dead parents.
- **Pinned build:** `LLAMA_SERVER_BUILD = "b12977"` in the sidecar must match
  `LLAMA_BUILD` in `ui/desktop/scripts/fetch-llama-server.js` (a sidecar test,
  `the_desktop_fetch_script_pins_the_same_build`, fails when they differ), which downloads
  per-platform archives at package time into `src/bin/llamacpp/` and checks
  each against its pinned SHA-256 (`ASSET_SHA256`, plus the LICENSE) before
  extracting — an asset with no pinned digest is refused, so a bump must add the
  digests from `gh api repos/ggml-org/llama.cpp/releases/tags/<build>`. Builds:
  mac arm64 = Metal, mac x64 = CPU only, win = Vulkan with CPU fallback via ggml
  dynamic backends, linux = CPU; CUDA stays opt-in via
  `BIOROUTER_LLAMACPP_BIN`. b12977 (2026-12-04, llama.cpp v1.1.1) is the first
  named release with the two fixes local decision models need (non-causal
  prompts batched with `--parallel` above 1, #32713; Clef-Flash on ARM CPUs,
  #32962). The pin before it, b11429 (2026-10-05), was the first build with
  every fix the two catalog models need (Qwen3 tool parser, `reasoning_effort`
  in templates, the Gemma 4 required-tool grammar fix, `-hf` skipping draft
  files), and b12977 carries them all. Measured on b12977 (2026-12-06, M4
  Max): the integration suite passed 11 of 11 for both models from an empty
  cache through `-hf <spec> --hf-file <file>`, the survey passed all seven
  checks for both, and the staged binary loads every library from its own
  folder; the speed figures above are b11429's. ⚠ ggml-org has replaced
  `Qwen3.8-27B-Q4_K_M.gguf` under the same name three times (2026-09-19,
  2026-11-08, 2026-12-01), always from the same weights and tokenizer. The
  2026-12-01 conversion fuses `attn_qkv`+`attn_gate` and
  `ssm_beta`+`ssm_alpha`, which b11429 cannot load (`tensor
  'blk.0.ssm_beta.weight' not found`), so on that pin a fresh download of the
  default model never starts. b12977 loads both layouts, and `MODEL_CATALOG`
  now pins the 2026-12-01 file (19,403,678,976 bytes), the one a download
  fetches and the live runs used. A copy of an older upload still launches
  and logs that it is not the pinned upload; a future SHA-256 check must decide
  what such a copy gets. Uploads, digests and what changed:
  [`docs/providers/llama-server/model-catalog.md`](docs/providers/llama-server/model-catalog.md#qwen38s-uploads).
  Bump the pin
  deliberately and smoke-test, because llama.cpp releases multiple times a day
  with no semver.
- **Linux floor:** llama-server needs glibc ≥ 2.35-ish plus `libssl3` and
  `libgomp1` (declared in the deb/rpm maker configs in `forge.config.ts`) —
  i.e. Debian 12+/Ubuntu 22.04+. Debian 11 runs the app but not local models.
- **HTTP routes:** `/llamacpp/status|ensure|warmup|delete|stop` in
  `crates/biorouter-server/src/routes/llamacpp.rs` (status includes the
  catalog and per-model suitability; ensure is async — poll status for download
  progress). The CLI's `biorouter models local list|pull|rm` resolve names the
  way these routes do: `pull` like `ensure`, `rm` like `delete`, and `list`
  labels the copy the sidecar would launch (HF cache before Ollama).
- **Frontend:** `LlamaServerInlineCard.tsx` (the first row of the Local tab,
  open by default in onboarding), provider ordering in `providerOrdering.ts`,
  tab + section order in `settings/providers/ProviderCatalog.tsx` (`ProviderGrid`
  is deleted). "Local ranks first everywhere" still holds for tab ORDER, which is
  fixed at Local · Institutional · Public. ⚠ The tab that opens *selected* is a
  different question and is computed, not fixed: a route hint (`?tab=public`)
  wins, then the tab holding `BIOROUTER_PROVIDER`, then Public when a coding
  agent reports `signed_in_subscription`, then Local — and never an empty tab.
  So a machine with a signed-in `claude` and nothing configured opens on Public,
  which is not a regression of the Local-first ranking. See
  [`docs/desktop-ui/provider-catalog.md`](docs/desktop-ui/provider-catalog.md).
- **Tests:** `cargo test -p biorouter --lib providers::llamacpp` (both
  modules), `cargo test -p biorouter-server --test llamacpp_routes`, and live
  end-to-end against the default `qwen3.8-27b` (a ~19 GB one-time download, or
  reuse `ollama pull qwen3.8:27b-q4_K_M`; `LLAMACPP_TEST_MODEL=gemma4-31b` or a
  raw spec switches it):
  `BIOROUTER_LLAMACPP_BIN=ui/desktop/src/bin/llamacpp/llama-server cargo test -p biorouter --test llamacpp_integration -- --ignored --test-threads=1`
  (11 tests, 450 s for Qwen3.8 on 2026-10-10 at b11429; on 2026-12-06 at
  b12977, 484 s for Qwen3.8 and 564 s for Gemma 4 from an empty cache, downloads
  included). Replies pass through text recovery first; its two tool tests refuse
  a call carrying the `recovered_from_text` marker, a check first run live in a
  second b12977 run the same day (cached files, 11 of 11: 372 s for Qwen3.8,
  466 s for Gemma 4). The survey's tool rows still accept a whole-reply JSON
  call. The binary leaves its last
  sidecar running at exit — statics never drop — and the next Biorouter
  process's `ensure()` reaps it. Checklist:
  [`docs/providers/llama-server/model-catalog-qa-checklist.md`](docs/providers/llama-server/model-catalog-qa-checklist.md).

### Ollama provider

`crates/biorouter/src/providers/ollama.rs` (what to send) and
`formats/ollama.rs` (the wire format). User-facing reference:
[`docs/providers/ollama/`](docs/providers/ollama/README.md).

- **Native `POST /api/chat`, not `/v1`.** Until 2026-10 the provider used
  `/v1/chat/completions`, which cannot set the context window. An Ollama whose
  default window was 4096 tokens (every CPU-only or low-VRAM machine) silently
  kept the first 4 and the last ~2046 tokens of the ~31-40k-token prompt; the
  model saw only the tail of the tool list and wrote invented tool calls as
  JSON text, while Biorouter believed it had 128k (a guess from the model's
  name) and compaction trusted the truncated usage. That was the "returns JSON
  instead of doing the task" report.
- **`options.num_ctx` on every request**, resolved once per (instance, model):
  `OLLAMA_NUM_CTX` → a context limit the user set (`BIOROUTER_CONTEXT_LIMIT`,
  or a limit that differs from the name-based guess) → 128k at ≥64 GiB of
  GPU-addressable memory (note: 48 GiB for Llama Server), else 64k — capped at
  the model's trained window from `/api/show` (`<general.architecture>.context_length`).
  The same number goes on turns, blocking calls and titles, because a different
  `num_ctx` reloads the model, and `get_model_config()` reports it so
  compaction and the gauge see the real window. A custom `ollama`-engine
  provider uses `BIOROUTER_CONTEXT_LIMIT`, not the built-in `OLLAMA_*` keys.
- **Post-load memory check:** native replies probe `GET /api/ps` once per
  observed window for the matching model's `size`, `size_vram`, `context_length`.
  The loaded context may be per-request or a whole multiple across parallel
  slots; compaction still sees the per-request window. Derived automatic
  windows stay automatic through provider rebuilds.
  An automatic window above 64k drops to 64k for later requests when
  `size_vram < size`, when the loaded allocation exceeds 75% of local system
  RAM, or when it takes at least 25% and less than 20% of RAM remains available.
  RAM checks are loopback-only; remote servers use their own GPU-spill figure.
  The cap is process-wide per host/model, including fresh providers serving the
  context gauge and reasoning-effort rebuilds. Turns, corrective retries,
  summaries and titles use it; the next request costs one reload. At the 64k
  floor it warns once rather than shrinking below the full agent prompt.
  Explicit `OLLAMA_NUM_CTX`/`BIOROUTER_CONTEXT_LIMIT` and recognised user model
  limits are preserved. A per-model limit identical to the name default has
  no provenance and remains automatic;
  use either explicit setting to pin that value. Restore bindings preserve the
  construction config rather than the reported live window. Server settings are
  never changed. Warnings name `OLLAMA_NUM_PARALLEL` (which multiplies the cache)
  and `OLLAMA_NUM_CTX`. Failed/missing probes are best-effort and retried later;
  a load failure before a reply cannot be repaired by this post-load check.
- **No silent cuts.** `truncate: false` turns an over-window prompt into a 400,
  mapped to `ContextLengthExceeded` in the canonical
  `utils::context_overflow_message` sentence (so the agent can tell when
  compaction cannot help) naming the setting to raise. For servers that cut
  anyway (Ollama 0.4.0-0.12.5, or the `/v1` fallback) `TurnCheck` discards a
  reply whose prompt count is implausibly small for the request's bytes (more
  than 12 bytes per token over 20 KB; 6 when the count has the shape of
  Ollama's cut, half a power-of-two window plus 1-8, because lfm2's 16,387 of
  32,768 ran at ~9.8): no text shown, no tool run. Before 0.4.0
  the count excludes the cache, so nothing is judged.
- **`/v1` fallback** only when `/api/chat` answers 404 with anything other
  than "model not found" (a non-Ollama server behind a custom provider);
  sticky per instance, text held until the size check passes.
- **Every request streams**, blocking ones collected, so `OLLAMA_TIMEOUT`
  (600 s) bounds silence, never a whole generation; a timeout is never retried
  (`TimeoutRetry::GiveUp`), a connection failure still is. One before the reply
  begins is `ProviderError::IdleTimeout`, naming the seconds, the prompt's rough
  size and the setting, and the agent does not re-send it either (it used to,
  as a network blip: diagnostics 20261006_2). An unpinned turn gets
  `num_predict` 16384, or 32768 when the model may think.
- **Thinking:** `think` only to models whose `/api/show` capabilities include
  `thinking` (others answer `think:true` with a 400). Quick sends `false`;
  Normal sends nothing unless `OLLAMA_THINK` is set; Deep sends the deepest
  declared level — `xhigh` for qwen3.8, never `high`, which its renderer
  rejects — or `true` for a boolean-only model such as gemma4. A pinned output
  budget under 1024 tokens sends `false` unless Deep: `biorouter configure`'s
  50-token probe otherwise came back as reasoning only (measured, Ollama 0.40.2).
  Titles: `think:false`, `num_predict` 128.
- **`keep_alive`** `OLLAMA_KEEP_ALIVE`, default `"30m"` (a number is seconds,
  `-1` keeps the model loaded), so a 27-31B model is not unloaded and its
  prompt re-processed after Ollama's 5-minute default.
- **Models:** `OLLAMA_DEFAULT_MODEL = "qwen3.8:27b"`; `OLLAMA_RECOMMENDED_MODELS`
  is that and `gemma4:31b` (a one-time warning below 32 GiB). The model list is
  what the user pulled, minus tags whose `/api/show` capabilities lack `tools`
  (the configured model always stays); `biorouter configure` puts the
  recommended pair (and its quantisation variants) first and cloud tags LAST,
  labelled. ⚠ `gemma4:31b-cloud` matches the variant prefix `gemma4:31b-`, so
  the variant match must exclude cloud tags or Enter saves an ollama.com model
  as "Recommended: Gemma 4 31B" (`commands/configure.rs` calls the provider's
  own `utils::is_ollama_cloud_model`). `OLLAMA_HOST` resolves exactly as Ollama's
  own client reads it (`resolve_ollama_base_url`: no scheme → 11434,
  `http://` → 80).
- **HTTP routes + desktop** (`crates/biorouter-server/src/routes/ollama.rs`):
  `/ollama/recommended` serves the recommended pair, a memory suitability
  rating and the resolved base URL to the onboarding card (`utils/ollamaDetection.ts`,
  which hard-coded `gpt-oss:20b` until 2026-10); `/ollama/context_window?model=`
  answers with the `num_ctx` a chat on that model would send, built through
  `OllamaProvider::from_env` + `context_window_for`, and
  `utils/liveContextWindow.ts` feeds it to the gauge in place of the
  name-pattern guess ("qwen" read as 128k) that hid the original bug. These two
  files and the route are the single sources of truth for the recommendation
  and the gauge's local window. `/ollama/recommended` also returns `tier`, the
  provider's own `tier()` for the default model: the onboarding card decides
  "this computer" and private from it, never from its own host list (`0.0.0.0`
  is Public, `::1` is Private), and keeps reachability (the CSP allows only
  `127.0.0.1`) as a separate question. Memory is `ollama::sizing_memory()`,
  shared by the route and the provider's `num_ctx` tier: on Linux an NVIDIA
  GPU's VRAM (`llamacpp_sidecar::discrete_vram_gib`), never system RAM, because
  the sidecar's `cpu_only` figure there describes its own bundled CPU build and
  Ollama ships CUDA. Deleting a Llama Server row that came from Ollama removes
  the tags whose `/api/show` FROM line names the listed blob, never
  `ollama_name`, because on Apple Silicon the bare tag is the MLX build.
- **Prompt clock:** for every provider the system prompt states the date, not
  the hour (`prompt_manager::render_prompt_clock`): a change anywhere in the
  system text throws away the provider's prompt cache from that byte on (Versa,
  2026-11: one changed clock line took cached tokens from 26,694 to 0;
  qwen3.8:27b: 107 s of prefill). The per-request `<info-msg>` (MOIM) blocks
  stay where each was first injected and a new one is appended only when its
  content changed (`agents/moim.rs`, extension_data `moim_anchors.v1`, kill switch
  `BIOROUTER_MOIM_ANCHORED`), so each request is the previous one plus its new
  tail: re-inserting the block at the tail every request kept Versa's cache to
  the 35k system+tools prefix (2026-11). The minute clock refreshes when a block
  is written anyway, or at most every 15 minutes. ⚠ **A new block goes after
  the person's own words, never ahead of them**: it is anchored after the last
  message of the request it is first sent with (the person's message, a steer,
  or the newest tool result; `choose_anchor`), and the stateless and kill-switch
  block goes at the end too. It used to be anchored ahead of the person's
  message, so a merged first turn reached Chat Completions as the block, a
  newline, then their words, and Baseten's gpt-oss-120b answered "How can I
  help you today?"
  (0 to 3 of 6 engaged with the block first, 6 of 6 with the words first,
  2026-12-08). A block a chat already stored keeps its place, `Before` anchors
  included, so its cached prefix holds; never re-anchor stored blocks.
- **Tier: a cloud model is Public even on a loopback host.** `tier()` is
  `self_hosted_tier(base URL)` (loopback → Private) EXCEPT when the model is
  served remotely: a tag that is `cloud` or ends in `-cloud`
  (`utils::is_ollama_cloud_model`), or one whose `/api/show` carries
  `remote_host`/`remote_model` (a cloud model renamed with `ollama cp`).
  Ollama forwards those to ollama.com, so they are Public with no affiliation.
  This makes the model NAME a tier input in both directions, as `OLLAMA_HOST`
  is: a local tag to a cloud tag lowers the tier, and back raises it, which is
  why `BIOROUTER_MODEL` is in `CAPABILITY_CONFIG_KEYS`. A request for such a
  model from an instance that already told the gates "Private" is refused
  before anything is sent.
- **Tool-call protocols:** every model's template decides what Ollama returns
  for a tool call (built-in Go renderer/parser, Harmony, a Go template's tag
  parser, the GGUF's Jinja template, or no tool support), so the same request
  yields structured calls, calls written as text, or an empty reply depending
  on the model. 12 models were probed on the wire (2026-10-10): `qwen2.5-coder:7b`
  and `phi4-mini` made 0 structured calls, `deepseek-r1:8b` fabricates tool
  output, `mistral-small3.2` returns empty replies on any argument named `name`.
  Handling, all measured against those captures:
  - **Text recovery** (`formats/text_tool_calls.rs`, wrapped around both local
    providers' streams — Ollama and Llama Server): TIER1 only, i.e. the WHOLE
    reply is one call object, an array/sequence of them, or phi4-mini's
    `type`-named array, optionally fenced, or one of those wrapped whole in a
    `<tool_call>` tag, closing tag optional (L8, seen live from
    qwen2.5-coder:7b) — never in `<tool_response>`, the RESULT tag, where the
    same model echoed and invented tool output. Guards: no structured call in the
    turn, finish reason not `length`, a closed key set (`name` + `arguments` or
    `parameters`, optional `id`/`type`), every name byte-identical to a tool in
    THIS request, argument objects with required fields and basic/direct types
    checked, all or nothing. Checks include nested properties/items and
    `additionalProperties: false` to depth 16. They do not resolve `$ref` or
    evaluate enum, composed schemas (`anyOf`/`oneOf`), or other JSON Schema
    constraints; those remain for the tool's normal argument handling. Text
    that could still be such a payload is held back while it
    streams (thinking is not). A recovered call carries `recovered_from_text`
    metadata and goes through the same approval path as any other. Prose plus a
    call (TIER2: ≤400 characters of prose, then one block that may itself be an
    array or sequence of calls) is recovered only by the toolshim, which is
    opt-in (`BIOROUTER_TOOLSHIM`) but runs on ANY provider, reads the reply only
    after it streamed, and has no finish reason to check.
    ⚠ Do not add parsers for `[TOOL_CALLS]`, Harmony or pythonic lists, nor
    Hermes tags beyond the whole-reply `<tool_call>` wrapper, "for robustness":
    none of them ever reached Biorouter as text — Ollama parses or swallows
    them — so such a parser would only ever see a model QUOTING one. Never
    recover from `<tool_response>`, the RESULT tag. A call inside prose is never
    acted on, not even by a retry: a quote cannot be told from an intention.
  - **Argument normalisation** (R16) on every call, structured or recovered:
    Cohere's `{tool_name, parameters}` wrapper is unwrapped, a stringified
    object/array is decoded and `"10"`/`"true"` coerced where the schema asks
    for a number/boolean (never where it allows a string); an enum violation is
    left for the tool to report, so the model sees the error.
  - **One corrective retry per turn**, Ollama's native path only (never `/v1`),
    shared by three triggers: (1) a `tool '<x>' not found` error (never read as
    "model not found"), re-asked with the tool list; (2) an empty reply to a
    request with tools whose tokens may be a call Ollama's parser swallowed —
    with no reasoning, more than 8 output tokens; with reasoning, always,
    because measured reasoning ran 2.4-4.7 characters per token and qwen3:1.7b's
    swallowed call fell inside that band (`TurnGuard::empty_reply`). The error
    then says only what the numbers show: "could not parse as a tool call" only
    beyond a ceiling for the reasoning (characters/2 + 16 tokens) plus 8, else
    "returned reasoning only (N output tokens)"; a reply cut at `length`, or
    one with no reasoning and at most 8 tokens, fails at once; (3) a WHOLE reply
    that is a call recovery declined (`text_tool_calls::attempted_calls`: a name
    without its `extension__` prefix, arguments that do not fit, the
    `<tool_response>` tag; several objects or an array, each one naming an
    offered tool), whose name stands for an offered tool. That one
    asks rather than orders, is skipped when the call echoes the conversation
    (made by an earlier turn, or quoted in a tool result or earlier assistant
    reply; `echoes_conversation`), and is best-effort: if it cannot be sent,
    fails or comes back empty, the turn ends with the reply already shown. A
    retry after shown text starts a new paragraph.
  - **A reply of calls nothing ran is SAID, never run** (diagnostics
    20261006_2): when a turn that offered tools ends on a reply made only of
    call objects written as text (`whole_reply_call_names`), `agents::reply_parts`
    adds one user-only inline notice after it ("Nothing ran: ..."), for every
    provider. It is stored, so a reload shows it, and every wire format drops it
    because it is not agent-visible. Calls Code Execution hides (`shell`,
    `text_editor`) still get no retry: the provider cannot see them.
  - **Tool roster for templates that hide tools** (R8): when `/api/show`'s
    template shows tools only next to the last user message (llama3.1,
    mistral-small3.2, mistral-nemo; `ModelFacts::tools_only_near_last_user`),
    `tool_roster` appends one line per tool (name, params, first sentence;
    ≤64 tools) to the system prompt on EVERY request for that model, so the
    prefix stays cacheable, plus one warning per model.
  - **No tool support** (`/api/show` capabilities lack `tools`, e.g.
    `gemma3:4b`, which 400s any request with tools): refused before sending,
    and hidden from the model list.

  Per-model matrix, models to avoid, and the guards:
  [`docs/providers/ollama/tool-call-protocols.md`](docs/providers/ollama/tool-call-protocols.md).
- **Tests:** `cargo test -p biorouter --lib ollama`, and live against a real
  Ollama with the two models pulled:
  `cargo test -p biorouter --test ollama_live -- --ignored --test-threads=1`
  (`OLLAMA_TEST_MODELS` replaces the list; it runs the real configure probe).

### Coding-agent providers (Claude Code / Codex)

Two providers that run inference on the user's **own vendor subscription** by
driving a coding-agent CLI they already installed and signed in to: `claude_code`
(shown **Claude Code**) and `codex` (shown **Codex**). BioRouter never sees a
credential — there is no base URL and no API key. Full reference:
[`docs/providers/coding-agents/`](docs/providers/coding-agents/README.md), whose
compliance page is required reading before research data goes near either.

- **Both are `ProviderTier::Public`, deliberately.** A consumer Pro/Max or
  ChatGPT Plus plan carries no BAA and no zero-data-retention agreement, so PHI
  must never reach them. Being Public is not an oversight — it is what makes the
  privacy bind gate (Gate A) keep them out of a clinical session.
- **The child is a whole agent, so its own tools are switched off and replaced.**
  `crates/biorouter/src/providers/coding_agent/` holds the shared machinery
  (`discovery` finds the binary without spawning it, `appserver` speaks the
  vendor protocol, `transcript` flattens the conversation into one prompt,
  `effort` maps the reasoning-effort setting onto each vendor's own ladder).
  The isolation flags are security-relevant, not hygiene: `--setting-sources ""`
  stops a hook in the cwd executing, `--strict-mcp-config` closes a measured MCP
  leak, and `--bare` must never be passed.
- **BioRouter's own extensions reach the child over one MCP relay**
  (`coding_agent/bridge.rs` + `routes/tool_bridge.rs`). MCP is the only channel
  that returns a result into a live turn, and the capability **rides the URL**
  (`/tool_bridge/{nonce}`) because Codex sends no auth header — which is why that
  one route is exempt from the secret-key middleware and absent from the OpenAPI
  spec. Tools still execute on BioRouter's side, behind its inspectors,
  permission mode, `.biorouterignore`, vault and privacy gates.
- **Install/sign-in state is reported, not guessed:** `/coding_agents/status`
  (`routes/coding_agents.rs`) backs the AI agents rows of the provider catalog's Public tab
  (`settings/providers/ProviderCatalog.tsx`; the state machine and controls are
  `onboarding/codingAgentControls.tsx`), on first run, on the provider page and in the Models
  page's Chat models, beside the Local tab's `LlamaServerInlineCard`. `CLAUDE_CODE_COMMAND` /
  `CODEX_COMMAND` override discovery.
- **Each picker is the CLI's own list, read once per CLI and shared** (`coding_agent/catalog.rs`):
  Codex's account `model/list`, and Claude Code's answer to the stream-json `initialize` control
  request (`list_models` when refused; no user message, never the `account` object;
  `claude_code/model_list.rs`), listed by each row's plain `resolvedModel`, never the
  `claude-fable-5-2[1m]` value. Keyed by the binary's file identity plus profile home and re-checked
  against `--version` on every read, one request per key at a time, pickers wait at most 3 s, a
  signed-out answer is never stored, a refresh that did not list (signed out, refused, failed) is
  remembered in memory for `NOT_LISTED_FOR` (60 s) per key and version so neither a picker nor
  `GET /coding_agents/status` (`catalog::needs_refresh`) starts a child per request, and the
  bundled fallbacks (`BUNDLED_MODELS` in `codex.rs`, default `gpt-6.2-sol`, and in
  `claude_code.rs`, default `claude-opus-5-5`) are pinned to
  `tests/fixtures/coding_agent/{codex/model-list-0.174.0,claude/initialize-2.1.337}-*.json`. A Claude
  id the CLI stopped listing goes in `CLAUDE_CODE_LEGACY_MODELS`, so it still runs. Claude Code
  sizes a chat with `claude_code_context_window`: its own `CLAUDE_CODE_WINDOWS` first (only ever
  below the registry; plain `claude-fable-5-2` is held at 200,000 until a real turn measures it),
  then the shared registry, then 200,000.
  A provider opts in with `ProviderMetadata::live_model_catalogue`; never branch on a provider's
  name. Codex Normal effort is the row's own `defaultReasoningEffort` (`effort.rs`).
- ⚠ **Updating a CLI always needs a person.** `POST /coding_agents/{provider}/update`, the Settings
  **Update** button and `extensionmanager__update_coding_agent_cli` run `coding_agent/update.rs`
  (the vendor's `update`, 5 minute bound, process group killed on Stop). The route asks the
  user-action proof; the tool parks a `requires_user_proof` card, so Auto mode, "Always allow" and
  a coding-agent child's bridge cannot grant it; `biorouter serve` withholds the tool and disables
  the button. Keep all three behind that proof.
- ⚠ **Installing runs only after the person's click on a card or row that shows the command**
  (models page design PR 5). The command is main's own entry (`ON_REQUEST_INSTALLS` in
  `dependencyChecker.ts`, held equal to `system::on_request_install` by
  `the_desktop_install_commands_match_these`), and **Install** runs that entry by name
  (`dep:install`), so what is shown is what runs. The button exists only where main started the
  daemon (`BIOROUTER_LOCAL_BACKEND`); a `sudo` command (Ollama on Linux) is never run from the
  app. A chat asks through `models__change install` / `sign_in`, which park a `ModelStep` card
  (`routes/models_tools/steps.rs`) that holds no input and can only be dismissed; the daemon
  probes for the tool and withdraws the card. The sign-in stays the person's, in their terminal.
- ⚠ **A stored account (`claude_code@lab`) signs in from the app; the main account never does**
  (provider accounts, P-1). **Sign in** sends main ONLY the account id over `terminal:sign-in`
  (`utils/accountSignIn.ts`); main checks it against the selector rule, builds the argv from its
  own bundled `biorouter` (`models profile login <id>`, no `PATH` fallback) and starts it in a pty
  with no shell, cwd the home folder. Never route it through `runInTerminal`, which types a string
  into whatever a pane runs, and never let a step card or a daemon reply carry a command that
  runs. Sign-out and removal go through `coding_agent/accounts.rs` alone (route, chat action and
  CLI), refuse a bare `claude_code`/`codex` from every door, and prove the folder first (Claude's
  `configDirectory`, Codex's empty-home `login status`) so a CLI that ignores the folder cannot
  sign out the person's own login. A full address reaches only a caller with the user-action
  proof (`reduce_address`); everyone else gets the hint. Guide:
  [`docs/providers/several-accounts.md`](docs/providers/several-accounts.md).
- **"Configured" means the key is saved AND the CLI resolves.** `check_provider_configured`
  (`routes/utils.rs`) asks `discovery::resolve_configured` — the lookup the status probe
  uses — so a command key naming a missing CLI is served `is_configured: false` with
  `unavailable_reason`, and `SwitchModelModal` shows that row disabled with the reason rather
  than offering a bind `from_env` would refuse. Sign-in is deliberately NOT part of it: learning
  it spawns the CLI, and `GET /config/providers` runs for every provider. See
  [`docs/desktop-ui/provider-catalog.md`](docs/desktop-ui/provider-catalog.md).
- **Tests:** `cargo test -p biorouter --lib -- providers::coding_agent providers::codex
  providers::claude_code` (the `--` is required: cargo takes one filter before it and rejects a
  second), `cargo test -p biorouter --test provider_model_refresh_claude_code` (a fake `claude`;
  the ignored `--test claude_code_model_list_live` asks the real one, and its
  `one_turn_reports_the_window_of_the_default_model` is the one real turn that measures the
  default model's window),
  `cargo test -p biorouter-server --test tool_bridge_routes`,
  `cargo test -p biorouter-server --test coding_agent_update_keyed` (its own binary: it installs a
  user-action digest), and `onboarding/codingAgentControls.test.tsx`. The live end-to-end tests need the real vendor
  CLIs installed and signed in.

### Model setup and checks (`model_setup`)

The service under the Models page: every chat provider, coding agent, decision model and speech
model with whether it is set up, where its key goes and its last check, and a check that each one
answers. Design and what PRs 1, 2 and 4 built: [`docs/providers/model-setup.md`](docs/providers/model-setup.md).

- **Where.** `crates/biorouter/src/model_setup/` (`status.rs` the rows, `checks.rs` the steps and
  the job registry, `store.rs` results and changed-at markers under `<data>/models/checks/`,
  `destinations.rs` the one "where does this key go" rule, which `/config/upsert` also asks),
  routes in `routes/models.rs` (`GET /models/status`, `POST /models/checks`,
  `GET /models/checks/{id}` and its cancel), and `biorouter models status` / `check` in
  `commands/model_checks.rs`.
- **Results never hold a value**: Biorouter's own sentences and an error class
  (`ProviderErrorKind::wire_code`), nothing a provider wrote. `results_never_hold_a_config_value`.
- **A stored result goes stale on a Biorouter write.** `model_setup::observe_config_writes()` is
  registered at `biorouterd agent` and CLI start (`the_cli_registers_the_observer`) and marks each
  written key's name; a target reads the names `KeyMap::reads` gives. A local download, delete or
  install calls `model_setup::changed`, and only the files `only_listed_writers_call_changed`
  lists may. A hand edit of `config.yaml` marks nothing, so the result keeps its age.
- **One provider constructor**: `checks::build_for_check`, the Gate H row
  `model_checks_build_providers_in_one_place` in `privacy_guard_wiring.rs` counts.
- **Who may check.** Starting or stopping a check asks `provider_choice_proof` (SD-22 admits the
  served person), and a private target also needs `HttpCaller::model_details_standing`. Reads need
  the secret only, with private rows and job details reduced (`reduce_for`, `reduce_job`). A job
  the page starts names no chat, so `GET /active_work` lists it only to private standing.
- **The page** is `ui/desktop/src/components/models/` (`/models`, on the navigation rail or
  under Components). It contains In use, Chat models (the provider catalog in `page` mode), Decision models and
  Speech models, each row with one status chip and one Check, and Check all through its popover.
  The page keeps a list of the check jobs it started (a row's Check during Check all is a second
  job, which the daemon runs beside the first), and Stop cancels every running one.
  Every `/models/*` request carries `userActionHeaders()`, or private rows come back reduced.
  Reset provider and model is under **Settings → Reset**. Keep the legacy keys in
  `MODELS_PAGE_LINKS` in `settingsSections.ts`. Direct users to the Models page
  for In use, Chat models and Speech models. `models/modelsCopyGuard.test.ts` fails
  on a new one. Reference: [`docs/desktop-ui/models-page.md`](docs/desktop-ui/models-page.md).
- **Tests:** `cargo test -p biorouter --lib model_setup`, `-p biorouter-server --test models_routes
  --test models_checks_no_user_key`, `-p biorouter-cli --test models_cli`, and with real keys the
  ignored `-p biorouter-server --test models_checks_live`. The page: `cd ui/desktop && npx vitest
  run src/components/models` (its browser test included).

**From a chat (PR 4): the `models` capability.** User guide:
[`docs/extensions/built-in/models.md`](docs/extensions/built-in/models.md).

- **Two tools, `models__read` and `models__change`** (`agents/models_extension.rs`, on by default).
  `PersonCapability::Models.offer` decides both from one `ModelsToolStanding` sampled per reader:
  a person's own chat, an installed host (`model_setup::tool_host::install`), and for the change
  tool a host that changes AND `user_proof_available()`. The roster filter (`ToolAudience::Model`
  in `agent.rs`) and the dispatch refusal (`authorize_requested_tool`) read the same standing, so
  a `serve` page and a terminal chat read only, and `POST /agent/call_tool` is refused
  (`direct_person_tool_refusal`). The CLI's `build_session` installs `ReadOnlyHost`;
  `biorouterd` installs `routes::models_tools::ChatModelsHost` beside Crew's.
- **No read sends a request, and every change is a card** (decision 10 reversed: no destination
  standing). The host parks a `ToolApprovalRequest` with `requires_user_proof` naming the
  provider, its tier and institution and the address its key goes to, one card per chat at a time
  (`OPEN_CARDS`), and re-reads the address snapshot after Allow (`ADDRESS_CHANGED_WHILE_OPEN`).
  Results for a public or bridged caller go through `reduce_for` / `reduce_job` / `reduce_check`
  (`tool_host::detail_standing`), and its `models` read of a private provider is the id and
  display name only. A model name the model passes goes through `tool_host::card_model_name`
  (one word, at most 200 characters) before any card text is built.
- ⚠ **`ProvenApproval` is minted only in `PendingUserActions::resolve_matching`**, for an allow a
  proven surface gave; `wait_for_approval` hands it back beside the outcome. `switch_chat` needs
  it to call `bind_chat_from_approved_card`, the only caller of `BindStanding::from_approved_card`;
  the `privacy_guard_wiring` census counts both, so a second door fails it.
- **The provider credential card** is `SecretDestination::Provider`, built only by
  `model_setup::credentials::park_provider_card`, which records the card in a registry bound to
  the chat and provider; `POST /action-required/secrets` refuses a provider card that registry
  does not hold. Its fields carry a `SecretFieldHint` (a key is masked and never prefilled, an
  address or setting is shown in clear and prefilled). The key is checked with the provider
  before it is saved (`build_for_check`, its Gate H row now counts `credentials.rs`): a refusal
  answers `rejected`, an address that does not answer `unreachable`, and only the second takes
  `saveAnyway`. `extension_install::ExtensionDestination` has no provider arm, so an extension's
  spec cannot carry one.
- **The DR-26 preview reads metadata and equals the bind**: `model_setup::preview::preview_axes`
  builds no provider, resolves each address with the provider's own function and asks its own tier
  predicate. `the_preview_axes_match_the_built_instance` builds every catalog provider and fails on
  a difference, so a new private provider needs its arm there.
  `ExtensionManager::cross_affiliation_preview` (two rows in `privacy_capability.rs`'s site
  table, and one call each in `privacy_guard_wiring`'s `resolve_extension` and `privacy_refusal`
  rows) gives the `switch_chat` card the warnings the bind would give. Every card that names a
  model (`switch_chat`, `set_default`, `set_worker`, `set_crew_task_model`, each `check` target)
  states the previewed tier through `Known::model_card`, never the provider's declared one, so
  an Ollama cloud tag reads Public.
- **A check's tool row draws the page's `ModelCheckList`**, running and finished
  (`models/ModelCheckToolSummary.tsx`, mounted in `ToolCallWithResponse.tsx`).
  `ModelsClient::register_dispatch` mints a progress token per dispatch, and `run_check` sends
  `ToolProgress::say` lines ("Checking 2 of 4: Versa API Azure, reply") whose `progress` is a
  rising counter with no total and whose `_meta` carries one entry per model under
  `CHECK_PROGRESS_META` (one string in `tool_host.rs` and in the renderer; they move together).
- **The composer and the message editor warn on a key shape** (`utils/apiKeyShape.ts`) with
  **Send anyway**; the person decides. Every composer send path asks (`holdForKeyShape` in
  `ChatInput.tsx`: Send, the queue a send joins while a turn runs, the steer chord), and so does
  an edit to a queued message (`MessageQueue.tsx`).
- **`set_default` writes through `write_default_provider` and adopts nothing**: it moves neither
  SD-12's launch pin nor SD-10's served standing, and `only_the_provider_routes_adopt` pins it
  as that function's second caller.
- **Tests:** `cargo test -p biorouter --lib -- model_setup models_extension pending_user_action
  person_tools`, `-p biorouter-server --lib routes::models_tools`, `-p biorouter --test
  privacy_guard_wiring --test privacy_capability`, `-p biorouter-server --test models_tools`
  (its own binary: the digest, the host and the pending actions are process-global),
  `--test models_read_no_user_key` (keyless, its own binary), and the
  vitest files
  `SecretRequestCard.test.tsx`, `ChatInput.keyPaste.test.tsx`,
  `ChatInput.keyPasteSteer.test.tsx`, `UserMessage.keyPaste.test.tsx`,
  `utils/apiKeyShape.test.ts`, `ToolCallWithResponse.modelCheck.test.tsx` and
  `modelCheckToolRow.browser.test.tsx`.

### Artifact side panel (desktop)

The right-hand panel is the **only** viewer for generated HTML artifacts,
files and application previews. A2UI components render in the answer itself.
A figure can include a click-to-open card for its separate HTML artifact.
Keep HTML out of the transcript. In a live chat the panel opens
automatically on the newest artifact; a saved or shared transcript opens nothing
until the reader clicks. Full rule, and the record of the inline renderer that
was removed to make it true:
[`docs/desktop-ui/artifact-display-surfaces.md`](docs/desktop-ui/artifact-display-surfaces.md).

- **Components:** `ui/desktop/src/components/artifacts/` — `ArtifactViewer.tsx`
  (the panel), `useArtifactPanel.ts` (its geometry + open/close state machine),
  `artifactUtils.ts` (detection + parsing helpers), `artifactTypes.ts`.
  Collection lives in `collectArtifactsFromMessages` in `components/BaseChat.tsx`.
- **Three transcript surfaces mount it, from one hook.** `BaseChat.tsx`,
  `sessions/SessionHistoryView.tsx` (History + a schedule's run detail) and
  `sessions/SharedSessionView.tsx`; the Skills page (`skills/SkillsView.tsx`)
  mounts it too, read-only, only for "Show provenance" (an item's `PROVENANCE.md`). ⚠ **`onOpenArtifact` is REQUIRED down the
  whole transcript chain** (`ProgressiveMessageList` → `BioRouterMessage` →
  `ToolCallWithResponse` → `MCPUIResourceRenderer`), so a transcript surface with
  nowhere to put an artifact does not compile. That is deliberate: the split this
  replaced existed *only* because two call sites omitted an optional prop, and an
  optional callback made the divergence invisible. Auto-open and auto-repair stay
  chat-only — a read-only surface passes no `onRenderError`, so the panel never
  installs the repair listener.
- **What reaches the panel:**
  1. `ui://` HTML artifacts from tool responses — A2UI figures and
     reports, and application preview cards (`create_app`, `configure_app`,
     `update_app`, `build_app`, `launch_app`, `preview_app` all return one).
  2. Files a tool call created, read off the call's **arguments** —
     `text_editor` (`write`/`str_replace`/`insert`/`undo_edit`, never `view`; ⚠ this
     line listed `create` and `diff` as commands until 2026-09-01 — `create` is not a
     command at all and `diff` is a *parameter* on `str_replace`, and `undo_edit` was
     missing),
     `write_file`/`create_file`/`edit_file`/…, and `shell` redirect / `-o`
     `--output` targets. Relative paths resolve against the session working dir.
     Only successful tool responses count. See `fileArtifactPathsFromToolCall`.
  3. File paths the assistant mentions in its prose (the original behaviour).
- **Every kind sits under one 32px preview bar** (`artifacts/PreviewBar.tsx`: name, meta,
  Copy, view switch), drawn from the artifact's metadata before the content loads. The content
  portals its count and actions into it (`PreviewBarMeta` / `PreviewBarActions`), and a layer
  that is fading out is wrapped in `PreviewBarGate` so it puts nothing into the bar. A tab that
  has been seen never shows a loading state again (`previewCacheRef`); a first load shows
  nothing for 200ms, then `PreviewSkeleton`'s three lines. A `ui://` artifact's meta is its
  transcript card's own word (Figure, Report, App; `artifactCardKind`), so the two never name
  one thing differently. In the header, a file gets a `⋯` menu (Quote selection, Send a region to
  the chat, Reveal in Finder); a figure, report, app or page would get a menu of one, so "Send a
  region to the chat" is a Camera icon button in the menu's place (pressed while a region is
  being picked, and a second press cancels). The one-item menu stays only where the action cannot
  work, a `biorouter serve` browser (SD-8), because its visible reason is what says why. The tab
  strip's edge fade is 32px.
- **How each kind renders:** HTML → sandboxed `srcdoc` iframe; images → inline;
  directories → `DirectoryTreePreview`, a left rail holding a filter box and an
  expandable `role="tree"` (branch chip and per-entry status dots on a
  `gitDirectory`) beside a live preview of the selected entry;
  `.md`/`.Rmd`/`.qmd` → rendered prose with a
  Preview/Raw toggle; `.csv`/`.tsv` → a real table (quoted fields honoured,
  capped at 500 rows) with a Table/Raw toggle; everything else → syntax-
  highlighted, line-numbered code with a language chip and Copy.
  **Every text preview sits on paper** (`.br-paper`, `--background-default`)
  with a 760px column (`.br-preview-measure`, `max-width: var(--measure-chat)`
  inside the scroller with responsive gutters) and one left edge for prose,
  code and tables. A2UI HTML figures and reports resolve their own paper. Preserve
  chart choices, uploaded figures and exports. Fenced blocks, inline code and
  notebook source sit in `--background-well`. Resolve `--selection-hue` and
  `--selection-alpha` by family and mode, including in sandboxed notebooks.
  Parchment and Roche Limit use orange at 24%, Alma Mater teal at 18%.
  Keep paper opaque, the sandbox and CSP intact and these rules in authored
  CSS in `main.css` ("Preview paper"), after the `code [class~='token']` rule.
  The pieces live in
  `MarkdownDocument.tsx`, `DelimitedTable.tsx`, `CodeBlock` in
  `ArtifactViewer.tsx`, and `styles/prismGrammars.ts` (raw CSV/TSV grammars,
  R/Python call tokens, log refinements).
- **Syntax highlighting** follows the app theme *and* the theme family. The one
  palette lives in `ui/desktop/src/styles/codeTheme.ts` and is selected as
  `codeThemesByFamily[useThemeFamily()][useResolvedTheme()]` — the identical
  expression in the panel, chat's markdown code blocks, `ToolCallWithResponse`
  and `NotebookPreview`, so they can never drift. The older `codeThemes.light` /
  `codeThemes.dark` export is Parchment-only back-compat with no consumers left;
  reaching for it pins code to Parchment under the other two families. Leaf
  components read the mode with `useResolvedTheme()` from `contexts/ThemeContext`
  — it falls back to `light` outside a provider instead of throwing like
  `useTheme()`.
  - **Never combine `wrapLongLines` with `showLineNumbers`** in
    `react-syntax-highlighter`: it then sets `display: flex` on every line
    (`highlight.js:106`), turning each token into a flex item and shredding long
    lines across the panel. The panel keeps line numbers and lets long lines scroll
    horizontally. Guarded by a test in `ArtifactViewer.test.tsx` — a short-line
    fixture will not catch this.
  - **Prism token classes are unprefixed and collide with Tailwind utilities.**
    A markdown table in a code block emits `<span class="token table">`, which
    Tailwind's `.table { display: table }` turned into a table box — one source
    line became a vertical stack of cells, orphaning the line numbers. `main.css`
    carries an unlayered `code [class~='token'] { display: inline; }` that wins
    over Tailwind's `utilities` layer regardless of specificity. *Unlayered* is
    the load-bearing part, not its position — it no longer sits at the end of the
    file, so grep the selector rather than reading the tail. jsdom does not apply
    Tailwind, so only a real browser catches this class of bug; sweep the panel
    with the harness (`.artifact-harness`) across md / csv / json / yaml / xml /
    R / py / sql / css / sh / toml / rs / ts after touching the code view.
- **No delete control on in-chat artifact cards.** Deleting an application
  is destructive (removes files from disk) and lives only in the **Applications**
  tab (`ApplicationsView.tsx`) — never on the in-chat card in `MCPUIResourceRenderer`,
  where a stray click would nuke an app. The card opens the panel, and that is all
  it does.
- **Auto-repair of a broken artifact only resumes a *live* conversation.** When an
  artifact iframe posts `biorouter-viz-render-error`, `handleArtifactRenderError`
  in `BaseChat.tsx` feeds it back to the agent to fix — but only if
  `shouldAutoRepairArtifact(chatState, lastAgentActiveAt, now)` is true: a turn is
  running, or one finished within `ARTIFACT_REPAIR_ACTIVE_GRACE_MS` (15 s). Once the
  chat has been idle longer than that (or is merely reloading a saved session), a
  failure surfacing now was introduced by the user managing the artifact afterwards
  — reopening an old figure, editing an app's code, deleting it — and must NOT
  silently resume a finished conversation. Pure and unit-tested in
  `BaseChat.artifacts.test.ts`.
- **Browser harness:** `ui/desktop/.artifact-harness/` mounts the real
  `ArtifactViewer` in a plain browser against fixtures produced by the real Rust
  tools, so the panel can be checked without launching Electron:

  ```bash
  PREVIEW_FIXTURE_DIR=/tmp/fx cargo test -p biorouter-mcp --test preview_fixture_dump -- --ignored
  AUTOVIS_DUMP=/tmp/fx/dashboard.html cargo test -p biorouter-mcp --lib \
    autovisualiser::tests::dump_sample_dashboard -- --ignored
  cd ui/desktop && PREVIEW_FIXTURE_DIR=/tmp/fx npx vite --config .artifact-harness/vite.config.mts --port 5199
  ```

- **Driving the real dev GUI:** `BIOROUTER_NO_HMR=1` freezes the renderer (no vite
  watching, no hot reload). Without it, any save anywhere under `ui/desktop/src/`
  full-reloads the page and destroys the chat session under test — which makes
  agent-browser/Playwright runs fail in ways that look like app bugs. Combine with
  the sandboxing and CDP port from `just agent-browser-ui`. It has a second
  consequence that reads as a completely different bug — it also blinds Tailwind's
  class scanner, so a *newly written* utility never reaches the stylesheet; see
  "Desktop shell geometry" below.

- **Launching the GUI from an agent shell — read
  [`docs/desktop-ui/launching-the-dev-gui.md`](docs/desktop-ui/launching-the-dev-gui.md) first.**
  `just run-dev` works at a human terminal and *cannot* survive a shell without a
  TTY. Five distinct failures there produce symptoms that read as application
  bugs, and three of them look identical from the outside:
  - `ELECTRON_RUN_AS_NODE=1` (commonly exported in agent shells) makes Electron
    exit instantly with no window and no error — always `env -u ELECTRON_RUN_AS_NODE`.
  - `electron-forge start` reads stdin for its `rs` command, so `< /dev/null`
    hands it EOF and it takes the app down with it. Wrapping it in `script` to
    fake a pty does not help; run the Electron binary directly against
    `.vite/build/main.js` instead.
  - a bare `npx vite` does **not** load `vite.renderer.config.mts`, so Tailwind
    never runs and the app renders as unstyled serif HTML that is fully
    functional — it looks like a broken app, it is a broken launcher. Always
    pass `--config vite.renderer.config.mts`.
  - verify native desktop behavior with Biorouter Copilot after per-request consent.
    Inspect the target app and capture its window through the native helper;
    avoid collecting unrelated desktop content. The removed script/capture
    routes must never be used as a fallback.

  Ruled out with evidence, so don't re-diagnose: Electron *can* open a window
  from an agent shell (a minimal app fires `ready` and stays alive), and the
  staged `ui/desktop/src/bin/` binaries are usually fine — check with `file`
  before suspecting them.

### Theme families (Parchment / Alma Mater / Roche Limit)

Read the [v16 design](docs/desktop-ui/v16-design.md) for typography, shapes,
family colors and the contrast requirements. Keep light/dark mode (`.dark` on
`<html>`) independent of family (`data-theme`). The three built-in families are
Parchment (default, warm ink and coral), Alma Mater (cool surfaces, navy ink
and blue actions) and Roche Limit (JupyterLab-inspired). Preserve System mode
and the existing preference sync. Keep theme installation out of the UI.

**A theme is ONE file.** `ui/desktop/themes/<id>.theme.mjs` is the source of
truth; `npm run themes` generates everything else:

- `src/styles/main.css` — the `:root[data-theme=X]` / `.dark[data-theme=X]` token
  blocks (inside a `THEMES:GENERATED` marker region)
- `src/styles/themes.generated.ts` — syntax palettes, terminal ANSI palettes,
  brand-mark inks, the family manifest and `THEME_FAMILY_IDS`
- `index.html` — the pre-hydration family list and the boot-splash CSS

Do **not** hand-edit those regions. `npm run themes -- --check` runs inside
`lint:check` and fails CI if they are stale.

Key invariants, each learned from a real bug:

- **`@theme inline` is load-bearing.** It emits `.bg-sidebar { background-color:
  var(--sidebar) }` and keeps `--color-sidebar` out of the cascade, so utilities
  are late-bound to the semantic token. Plain `@theme` would freeze values at
  build time and break scoped theming with no test failing.
- **Light block must precede dark.** `:root[data-theme=X]` and
  `.dark[data-theme=X]` have identical specificity (0,2,0) — only source order
  separates them. Reversing the pair renders light tokens in dark mode while
  every contrast ratio still passes. `check-contrast.mjs` asserts the ordering.
- **One token contract, two sets of surfaces.** Parchment and Roche Limit
  share neutrals. Alma Mater defines its own surfaces, borders, focus colors,
  fills, off track, selection, shadows and avatar palette. Geometry and motion
  stay structural. A nav icon takes its local muted label ink. Check every
  family and mode in `styles/themeNeutrals.test.ts` and `check-contrast.mjs`.
  Resolve graph grounds and credibility colors, preview paper and native
  window colors on family-only changes too. Native chrome follows
  `--background-app` via a validated appearance, with no colors sent over IPC.
- **Keep the contrast floors.** Measure text and syntax at 4.5:1, selected
  syntax and essential marks, focus edges and active bars at 3:1. Check the
  actual composited washes on each ground, including popovers. Accent badges
  use 12% light and 16% dark, Alma Mater 16% in both. Its critical action uses
  14%. Keep reference chips and privacy classifications distinct. Preserve
  avatar separation, terminal per-slot floors and the graph palette checks.
- **Red is rare** ([design.md](design.md) 9.14; owner, 2026-11-12). The danger
  tone is drawn in INK at the token layer: `--text-danger` is the primary ink,
  `--background-danger` the secondary ink and `--wash-danger` that ink at 8%, in
  every family and mode, so a failure, a risk chip, a destructive button or an
  error note reads calm and is identified by its words and glyph (`FAILED_GLYPH`,
  a circled ✕, for a failed transcript line; the Destructive risk grade is the
  `strong` neutral Badge). Red is left for real danger only: `--border-danger`,
  the edge of an invalid field or a refusing drop zone, and Button `critical`
  (`--background-critical`, `--text-critical`), the danger zones' buttons in
  Settings → Reset and a Crew channel's About. Never bring red
  back with a hex or a `--color-red-*` utility; `styles/redIsRare.test.ts` holds it.
- **Use Field type roles.** Schibsted Grotesk for UI and reading, Source Serif 4
  for editorial headings. Alma Mater uses the Helvetica Neue system stack
  with EB Garamond 500 for greetings only. JetBrains Mono 12/20 is shared by
  code, terminals and graph fallbacks. On font readiness remeasure terminals
  and repaint canvases without blocking launch. Ship local WOFF2 files with
  their licenses, including both package and upstream OFL notices for Field.
  Keep CSP intact and use only trusted embedded data fonts in isolated previews.
- **Use the [shared corner and hit target roles](docs/desktop-ui/v16-design.md#corners-and-hit-targets).**
  Nested marks take 2px, controls 4px, blocks and floats 6px, dialogs and
  frames 10px. Keep active rails square-ended and reserve full rounding for
  real circles. Button targets are 28px or 32px at scale 1.
- **Read `terminalGround` per family.** All three use `--background-muted`
  in both modes. Its value varies. Measure ANSI colors on the resolved ground.
- **Derived, never authored:** terminal/code/splash grounds, picker label and
  swatch, the family list. These are the values that historically drifted.
- **`check-contrast.mjs` discovers families** from the stylesheet; a new family
  is audited with zero edits to it (1148 assertions at three families, measured
  2026-10-11 with `npm run check:contrast`; it was 330 on 2026-08-08, and the
  redesign's fill and dark-popover rows are added per family too. Re-measure
  rather than trusting this figure).

Design docs: [`docs/design/theming/theme-system-architecture.md`](docs/design/theming/theme-system-architecture.md)
(architecture + the decisions and their reasons), plus one per family —
[`design.md`](design.md) at the **repo root** (Parchment; note it self-reports an
older version than the tree), and `docs/design/theming/alma-mater-theme-tokens.md`
and `docs/design/theming/roche-limit-theme.md`.

### Desktop startup path (issue #88)

The app used to freeze for seconds on launch, and the cause generalises past the
one bug: **the Electron main thread was running synchronous `spawn`s** — version
probes for the dependency check, then the updater — so the window could not paint
until every probe returned. Fixed in `ui/desktop/src/main.ts` +
`utils/startupSchedule.ts`; the write-up worth reading before adding anything to
launch is
[`docs/desktop-ui/startup-freeze-and-main-thread-blocking.md`](docs/desktop-ui/startup-freeze-and-main-thread-blocking.md).

- **Keep the splash self-contained.** In `ui/desktop/index.html` show the
  outlined B1 mark only if startup is still pending after 400ms. Honor the
  initial theme and reduced motion without waiting for a font. Preserve the
  splash dismissal event and busy state for the initial provider check.
  Retain the desktop daemon retry and restart notice outside the column when
  it is closed. See [launch and recovery](docs/desktop-ui/v16-design.md#launch-and-recovery).
- **Nothing synchronous goes on the main thread at startup.** `runProbe` in
  `utils/dependencyChecker.ts` is the async replacement for `spawnSync` that
  every dependency check now goes through, and `utils/startupSchedule.ts`
  decides what is allowed to run before first paint. The updater no longer runs
  immediately either — it was heating the machine right after launch. `runProbe`
  has its own test binary (`utils/runProbe.test.ts`) because its mapping of a
  child's outcome onto `{ ok, code, timedOut }` is what decides whether the user
  is told "failed", "timed out" or "not installed".
- **`utils/mainThreadWatchdog.ts` reports a blocked main thread** instead of
  leaving the next freeze to be guessed at, and
  `ui/desktop/scripts/measure-startup-freeze.mjs` is how you measure one.
- **A failed dependency is actionable, not a dead end.** `DependencySetupModal`
  offers one-click installs (serialized — one installer at a time), and every
  dependency surface carries a "Debug with Biorouter" escape hatch
  (`utils/launchDependencyDebug.ts`, `utils/dependencyDebugPrompt.ts`) that hands
  the failure to the agent. The terminal half is
  **`biorouter doctor --fix [DEP]`** (`commands/doctor.rs`).
- **Background extension-update failures are reported** (`ExtensionUpdateReporter`);
  they used to fail silently.
- ⚠ **On Windows an absolute path must not be routed through `cmd.exe`** — doing
  so was one of the four defects an adversarial review of this branch found.

### Desktop shell geometry

Use the [v16 design](docs/desktop-ui/v16-design.md) across themes. The shell
lives in `Layout/shell.css` and `Layout/yieldLadder.ts`. Keep the 44px chrome
bands aligned and use `--tab-height` for tabs. Reserve the native window controls
and keep interactive controls out of draggable regions.

- **Navigation and conversations have separate width rules.** The 64px rail
  shows the B1 mark and links to pages, with Settings at the bottom. Keep a
  keyboard name and a focus or hover label on each icon. In a short window the
  rail compacts below 770px and collects destinations under Components below
  706px. Keep policy and platform visibility checks in the compact menu.
- **The conversation column** can dock from 1170px. Its preferred width is
  216–360px, initially 260px (`ui/sidebarWidth.ts`). Preserve 816px for the
  chat and 94px for the rail and gutters. Limit the displayed width to 260px
  plus the excess over 1170px, up to 360px. Retain the stored preference when
  the window forces a narrower column. Support keyboard resizing and double-click
  reset. At 815–1169px keep the rail and overlay the column. Below 815px move
  navigation into the sidebar. Crew can use the same column for its workspace.
  The desktop floor is still 721px (two 360px panes and a 1px splitter).
- **Conversation rows** share their pitch with group headings, Show more and
  inline rename. Keep the focus edge visible over selected and hovered fills.
  See [the sidebar chat list](docs/desktop-ui/sidebar-chat-list.md).
- **View options** shows both choices in its trigger. Group by Date, Folder or
  None and sort by Last activity, Created or Name. Default to Date and Last
  activity. Keep the arrangement pure in `BioRouterSidebar/sidebarChatView.ts`.
  The choice is per viewer, in `localStorage` key `biorouter:sidebar-chat-view`,
  clamped field by field on read and synced across windows by the `storage` event
  (`useSidebarChatView.ts`); collapsed folders live in
  `biorouter:sidebar-collapsed-folders` (at most 200). The row menu is one
  component shared with History and the tab strip (`chats/ChatRowContextMenu.tsx`:
  Rename, Open in new tab, Open in new window, Diverge, Export…, Copy chat ID,
  Delete chat…), and **Rename is in place** (owner message 4): from the menu, `F2`
  on a focused row, or `⌥⌘R` (`F2` on Windows and Linux) for the current chat,
  committed through `renameSessionOptimistically` (`utils/sessionNameSync.ts`), the
  one function every rename surface calls.
- **Only the lines near the viewport are rows** (R-28; `sliceSidebarLines`,
  `sidebarLinesInView` and `nextSidebarDrawRange` in `sidebarChatView.ts`). The
  whole list is held and arranged, so its order is always complete, but every line
  outside the lines in view plus `SIDEBAR_RENDER_OVERSCAN` (12) on each side is
  folded into one `.br-chat-row-gap` placeholder of exactly its height, so the
  scroll height and every drawn row's place are unchanged. The pitch is read off a
  drawn row (`measuredLinePitch` in `RecentChats.tsx`), never assumed: the Text
  size preference scales the 28px row and its 2px gap (32.1px a line at Standard,
  the default, and 34.5px at Large), which is also why the placeholder scales its
  own 2px. Kept drawn whatever the range: the focused line (row, folder header or
  Show more), the current chat
  (so the list's single Tab stop stays on it), a row being renamed or just renamed,
  and a line whose right-click or `⋯` menu is open, so focus, an open menu or the
  editor is never unmounted under the person. ⚠ No row mounts a Radix menu root:
  the list has ONE non-modal right-click menu that opens on the row the event came
  from, and a `⋯` is a plain button (`LazyMenuButton`) until it is focused or
  pressed, because every mounted root adds document `keydown` listeners that each
  key press and view switch then paid for, row by row.
- **One sidebar request may carry the whole list** (R-28, owner message 14).
  `GET /sessions/sidebar` clamps `limit` to `MAX_SIDEBAR_SESSION_LIMIT`, 2,000
  (`routes/session.rs`; it was 50), so a non-default view, which needs every chat
  before it can arrange them because the server pages in last-activity order only,
  reads the rest in one request (`useSidebarSessions({ loadAll: true })`, capped at
  `SIDEBAR_SESSION_LOAD_ALL_CAP`, shown once when the read completes): 3.0 s to
  0.2 s for 2,000 chats against a debug daemon, per the constant's own comment. The
  page is a keyset over `ORDER BY s.updated_at DESC, s.id ASC` that walks
  `idx_sessions_updated` (the type filter is written `+s.session_type` to keep the
  planner off `idx_sessions_type`; `the_summary_listing_walks_the_updated_index`
  pins the plan), with `EXISTS` and correlated `COUNT(*)` probes in place of the old
  `JOIN messages … GROUP BY`. History's `GET /sessions` shares the shape
  (`full_listing_sql`, `the_full_listing_walks_the_updated_index`). ⚠ Privacy
  filtering did not change: it is still a SQL predicate
  (`AND s.privacy_tier = 'public'`, which fails closed, for a caller whose
  `lists_session` refuses a private chat), the cursor names the last row the page
  RETURNED, and the 2,000 bound is not a privacy knob. Every page the renderer
  asks for carries `userActionHeaders()`, or private chats silently drop out of a
  re-sorted list.
- **`--measure-chat` is a flat `760px`.** It was briefly widened into a clamp and
  that was wrong for this measure specifically — a 1180px composer is a line of
  prose the eye has to track back across. `styles/measures.test.ts` asserts the
  whole string, because every loose matcher (`/760px/`) is satisfied by
  `clamp(760px, 78%, 1180px)`, the value being ruled out.
- **Chat tabs** sit in a scrolling strip before Show all chats and New chat.
  Measure without the overflow button first (`chatGroups/chatTabLayout.ts`),
  then reserve the necessary controls and use whole slots of 136–240px.
  Keep the active tab visible, preserve the private lock and running status,
  and leave unused space draggable. Filter tabs appears at eight entries.
  Keep full keyboard navigation, drag, split and rename behavior.
- **Chat summary is opt-in** (rung 0, `Layout/yieldLadder.ts`). A missing or
  invalid `biorouter:summary-rail` preference means closed. Sync explicit
  choices between windows. Dock only after a turn, with no stacked preview
  or mobile layout, and at least 1366px in the pane after a side preview.
  The 280px rail leaves 1086px for the centered transcript. Hide immediately
  on loss of room and wait for 160ms of steady width before docking again.
  Keep the same content in a 280px popover where docking cannot fit. Never
  rewrite the preference on resize. Snap the grid and animate only the column
  glide and card. See [Chat summary](docs/desktop-ui/chat-summary-rail.md).
- **A pane too small for its chat shows a placeholder (rung 5, D-45)** (`paneFit` in
  `Layout/yieldLadder.ts`, `chatGroups/ChatPaneFrame.tsx`, `chatGroups/CompactPane.tsx`;
  [`docs/desktop-ui/compact-panes.md`](docs/desktop-ui/compact-panes.md)). In a split, a pane under
  360px wide (`CHAT_MIN_WIDTH`) or 270px tall (band 44 + composer bar 130 + four transcript lines)
  shows its chat's glyph, title and state, and returns at 372 by 282. A lone pane is never replaced.
  ⚠ The chat stays mounted: it moves into an absolutely positioned box held at `--pane-min-width` by
  `--pane-min-height`, made `inert` and hidden with `visibility: hidden` plus `opacity: 0`. Never
  `display: none` (it feeds every observer a 0px box and a 0 scroll offset while hidden) and never a
  conditional render (it loses the draft, the stream and the terminal). The pane is
  `overflow: hidden`, not `clip`, and resets its own scroll, because a `scrollIntoView` inside the
  oversized box would otherwise scroll an ancestor. The size is the pane's `getBoundingClientRect`,
  never the viewport; `styles/paneFloor.test.ts` pins the CSS floor to the constants, and
  `composerCard.browser.test.tsx` pins the composer bar height the height floor is built on.
- **Home uses the width of its content** ([narrow windows](docs/desktop-ui/narrow-windows.md)).
  The same fluid `ChatInput` narrows with its available column. Home's usage
  card shows only at its whole 760px measure, because its heat
  map is the one thing on Home whose size is computed; narrower, it steps aside
  rather than shrink. On a short window it yields before it can touch the composer:
  the whole card while the greeting, the card and a 24px gap fit, then the tiles
  only (the heat map and footnote fold), then no card. The decision is
  `homeUsageFit` (`sessions/homeUsageFit.ts`, pure, kept by `useHomeUsageFit`); a
  fold CLIPS the box to zero height and never unmounts it, so the card's natural
  size is measured in every state and the answer cannot feed back into its inputs.
  ⚠ **The desktop never shows the sidebar drawer.** `useIsMobile` is true under
  930px, and the drawer is the `biorouter serve` browser's (`ui/sidebar.tsx` gates
  it on `isBrowserSurface()`); the desktop keeps the overlay at every width it
  allows, because every page band's titlebar reserve keys on
  `[data-slot='sidebar'][data-state='collapsed']`, which the drawer does not render,
  and in it page titles slid under the traffic lights. `AppLayout`'s width watcher
  is a LAYOUT effect so a window opening below rung 1 is an overlay before the page
  measures itself; as a passive effect, a reload at the floor merged a fitting
  two-pane split (`ChatGroupsShell` read the box beside the docked column). Its
  cleanup must not lift the overlay class (it re-runs on every toggle, and a lifted
  class mid-commit stops ⌘B moving focus into the overlay); an unmount-only effect
  removes it. ⚠ The
  Knowledge band is the
  widest band at the floor: while the reserve and its Sources/Graph pair share it
  (a collapsed sidebar and a pane under 860), its counts fold (`main.css`, "THE
  WINDOW FLOOR, KNOWLEDGE'S PART"). Tests: `sessions/homeUsageFit.test.ts`,
  `sessions/homeLayout.browser.test.tsx`, `Layout/windowFloor.browser.test.tsx`,
  `Layout/AppLayout.test.tsx`.
- **Fills before lines** (R-27, owner message 13). In-page containers and
  controls are a subtle solid fill with no resting outline: `--background-fill`
  (`#f4f4f2` light, `#232320` dark) at rest and `--background-fill-strong`
  (`#eaeae6`, `#2c2c29`) for hover and press in Parchment and Roche Limit.
  Alma Mater supplies its own pair through the theme generator. Write
  `bg-background-fill border border-transparent`, plus
  `hover:bg-background-fill-strong` where the box answers the pointer. ⚠ Keep the
  1px border, transparent, never `border-0`: no geometry moves between the
  bordered and the filled look, and forced colours repaint the fill as Canvas and
  draw the transparent border in the system ink, which is the only edge such a
  box has there (`styles/fillTokens.browser.test.ts`). ⚠ **A fill never sits on a
  fill.** Inside a filled box (`Card`, every `Note`, a dialog's inner panel and
  row, a washed list row, or anything given `.br-fill-surface`) controls rest one
  step back on `--background-default`; on a recessed ground (`.br-ground-recessed`:
  the sidebar, the `--background-muted` grounds, the page band) they rest one step
  in, on the strong step, because the rest fill IS the ground there. Those grounds
  set three private variables the primitives read (`--br-control-ground`,
  `--br-control-hover`, `--br-track-ground`); never set them at a call site. A row
  list that reads apart by air and the hover wash drops its hairlines with
  `.br-rows-flat` (forced colours bring the line back). **Lines stay only where
  they are structural**: the 44px band's bottom edge, pane dividers and resize
  handles, table rules inside a filled table, a dialog footer's scroll edge, and
  floating surfaces (menus, popovers, tooltips, dialogs and toasts keep a hairline
  and a shadow so they hold up in dark). Checkboxes and radios keep a control
  edge at 3:1. The switch has a flat 14px thumb, muted off and on-accent on.
  Alma Mater adds an inset control edge when off and unfocused.
  ⚠ **Text fields have no resting border**: a field is
  found by its fill, its label or placeholder and its place, and draws
  `--border-focus` while focused or `--border-danger` while invalid. That
  accessibility trade-off is recorded in [design.md](design.md) 9.11 (the rule,
  the contrast floors `check-contrast.mjs` holds); the per-control table and the
  three variables are in
  [`docs/desktop-ui/shared-controls.md`](docs/desktop-ui/shared-controls.md)
  ("Fills before lines"). A dark popover re-points the strong step one step deeper
  (`.dark .biorouter-popover-surface`), so a field there rests as a quiet well and
  still shows hover. Crew's own `crew-*` recipes keep their lines; the shared
  primitives Crew renders take the fill like everywhere else (ruling 12). The
  composer card (a chat's, Home's and the message editor's) is the one exception
  (R-32, next bullet).
- **The composer is a ONE-LINE card and one muted footer line** (owner,
  2026-11-13; `ChatInput.tsx`, `ChatInput.structure.test.tsx` pins the shape).
  The card holds the queue, notices and chips, then ONE row
  (`.br-composer-row`, `composer/composer.css`): `+`, the text, the microphone
  and Send/Stop. The text grows upward with what is typed and the controls keep
  to its last line; a decision chat draws no `+`. The `+` is the only way to
  attach, mention, run a command and switch tools: one popover
  (`composer/ComposerPlusMenu.tsx`, next bullet but three). Under the card, a 12px muted footer
  (`bottom_menu/ComposerFooter.tsx`): the working folder on the left; the model
  and effort chip (moved out of the card, its menu opening ABOVE the card through
  `ModelsBottomBar`'s `menuClearOf`), the context ring and the chat's cost on the
  right; the folder and the model on Home. Sending plays a short lift of the sent
  text and Send's arrow (`composer/useSendMotion.ts`, transform and opacity only,
  none under reduced motion), and Send's arrow settles in on the spring when the
  field goes from empty to written (`data-armed`). The two readouts, the
  context ring and the cost, open the same light hover card (`bottom_menu/useFooterCard.ts`,
  `bottom_menu/FooterCard.tsx`) with one behaviour: a hover previews it after
  300ms and a Tab at once (its trigger holds nothing), a click, tap, Enter or Space keeps it
  (its trigger holds `--background-fill-strong`, `data-pinned`), a hover never
  replaces a kept card, Escape or a press outside closes it, one card is open at
  a time, and it hangs above the composer card. That is the app's one pointer
  rule, "hover peeks, click pins" (`design.md` D-43; `docs/desktop-ui/shared-controls.md`,
  "Hover and click"). A new readout uses that card, never a `Tooltip`
  (`docs/desktop-ui/shared-controls.md`, "Composer footer cards"). The working
  folder is a control, not a readout (owner, 2026-11-19): like the model chip, its
  hover shows the dark label `Tooltip` and its click does the job in one step,
  opening the folder chooser while the chat is empty; once the chat has a message
  the folder is fixed, the click opens the folder access card instead, and the
  daemon refuses a working-folder change (`docs/desktop-ui/shared-controls.md`,
  "The folder chip").
  The card's classes live in one module,
  `composer/composerCard.ts`, and Home renders the
  same `ChatInput`, so the two never differ. Its surface,
  `composerCardSurfaceClassName`, is also what the in-place message edit card in
  `UserMessage.tsx` wears, because editing a message is writing in a composer
  (coordinator ruling 21). ⚠ **The composer card is the one box the fill rule
  does not reach** (R-32, owner message 17, 2026-10-11, superseding R-27 for this
  card only, in a chat, on Home and in the message editor): it is the page
  ground (white in light) with its pre-R-27 resting 1px hairline, not the grey
  fill, and it carries no `.br-fill-surface`, so what sits in it rests as on any
  page ground. Do not
  "fix" it under the fill rule. Alma Mater uses a control edge at rest and
  adds a 1px inset accent on idle textarea focus. Preserve the working sweep.
  The focus edge is that same 1px border turning
  `--border-accent` (the family accent, coral in Parchment; not `--accent-muted`,
  which at 2px reads as a thick warm-grey band), and it is **authored CSS**:
  `.biorouter-composer-card:has(textarea:focus)` in `main.css`, unlayered so it
  beats the card's border utility, and never a Tailwind `has-[...]` variant at
  the call site. The working sweep rides the same border
  (`.biorouter-composer-card[data-working='true']`). Crew's composer writes the
  same class and the same resting pair, so it shares the hairline and the focus
  edge; only `ChatInput` sets `data-working`, so the sweep is the chat's alone.
  - ⚠ **The reason generalises far past the composer: a newly written Tailwind
    class can silently fail to generate.** Under `BIOROUTER_NO_HMR` the renderer
    runs `watch: { ignored: ['**'] }` (`vite.renderer.config.mts`), which is the
    same signal Tailwind's scanner uses to notice new class strings. Three
    spellings were each measured in the running app — the class on the element, a
    focused `textarea` descendant, and no matching rule anywhere in the
    stylesheet. Clearing `node_modules/.vite` changed nothing. Nothing
    load-bearing should depend on class-scanning having worked; author the rule.
  - `styles/composerFocus.test.ts` asserts the declaration **at the source**, and
    has to: jsdom has no layout engine, never runs Tailwind and does not evaluate
    `:has()`, so a component test that focuses the textarea and reads
    `borderColor` sees the resting value and passes whether the rule exists or
    not.
  - **The working folder is a CONTROL, like the model chip** (owner, 2026-11-19,
    D-43 amended; `bottom_menu/DirSwitcher.tsx`): a hover or Tab shows the app's
    label `Tooltip` (the model chip's and the microphone's, with
    `useSurfaceTriggerHint`): "Working folder: ~/…" (`tildePath` + `PathSegments`,
    `.br-folder-tip__path`, never mono) and one status line. While the chat is empty
    (Home, or no messages yet) the click opens the native chooser directly, with no
    card. Once it has messages the folder is fixed (#44; the daemon's
    `try_update_working_dir_if_empty` answers 409 too), the tooltip says "Fixed for
    this chat", and the click opens the folder access card (`FolderAccessCard`,
    kept from the start, never on hover), which lists the chat's other approved
    folders with Revoke. ⚠ That card is the desktop's and the browser's ONLY revoke
    control (`docs/security/folder-access.md`); do not drop it to make the locked
    chip inert. It still joins the line's `FooterCardGroup` (one card at a time).
    The card writes a path as `~/…` in the sans reading (`FooterCardPath`,
    `utils/folderPath.ts`), never mono, and has no Choose folder… button.
  - **The `+` popover's switcher never moves** (R-25, owner message 13).
    `composer/ComposerPlusMenu.tsx` (which replaced the `+` menu AND the Tools
    chip, owner 2026-11-13) opens one popover above the `+` holding one list at a
    time and the Add | Extensions | Skills | Knowledge `SegmentedControl` as its
    LAST child. A click on `+` always opens on Add (attach files, mention,
    commands, decision monitors: the menu recipe's rows); the other three are the
    tool lists (a search field, a scope line saying where a change applies with
    Enable all or Disable all, the switch rows). It is the model menu's width
    (owner, 2026-11-19): ONE token, `--composer-popover-width` (288px, `main.css`),
    sets both (`.br-plus-popover`, `.br-model-menu`); never write a second literal.
    At 288px four equal columns cut "Knowledge", so the control runs in `fit` mode,
    each segment its label plus 4px a side plus an equal share of the room
    (`composer/composerPopovers.browser.test.tsx` measures both widths and every
    label whole at the three Text sizes). The control rides the
    popover's bottom edge, 6px above the `+` (`sideOffset`): Radix places a `side="top"` popover by its bottom, so a
    longer or shorter list grows or shrinks it upward. ⚠ `avoidCollisions={false}`
    is load-bearing (collision handling would flip the popover below the chip or
    slide it along it); the room above caps the height instead, through Radix's
    available-height variable in `.br-picker-popover`'s `max-height`
    (`pickers.css`) and `TOOLS_POPOVER_COLLISION_PADDING`, whose 52px top keeps
    the search field off the 44px drag band. DOM order is the visual order, so
    Tab walks top to bottom. `composer/plusPopover.browser.test.tsx` measures the
    control 14px above the `+` in every list at two window heights.
  - **Effort is a three-stop slider** (R-26): `bottom_menu/EffortSection.tsx` in
    the model menu (`settings/models/bottom_bar/ModelsBottomBar.tsx`, opened from
    `bottom_menu/ModelEffortChip.tsx`), Quick, Normal and Deep, applying at once
    through the same store and scope the radio rows used
    (`setReasoningEffort(scope, …)`, `store/reasoningEffort.ts`); the level
    descriptions sit in an InfoTip the thumb is described by. The primitive is
    `components/ui/slider.tsx`, built in house because `@radix-ui/react-slider` is
    not a direct dependency and nothing may be installed: named stops here (its
    `NumberSlider` takes any step or two thumbs, for a question in an answer), the
    THUMB is the `role="slider"` with `aria-valuetext` set to the stop's label,
    arrows, Home, End and Page keys (mirrored in RTL), and a press that snaps and
    drags stop to stop; its geometry and colour are authored `.br-slider*` rules in
    `main.css`. Tests: `ui/slider.test.tsx`, `ui/slider.browser.test.tsx`,
    `bottom_menu/effortSection.browser.test.tsx`.
- **Icons: one registry, one glyph per concept** (owner messages 7, 9 and 11;
  [design.md](design.md) 9.8). `components/icons/app-icons.tsx` is Lucide through
  `light()`, with 1.25px non-scaling strokes on line geometry and `currentColor`.
  Use 16px by default and 20px in an empty tile. Status frames are 18px squares
  at (3, 3) with 2px corners on a 24px grid. Preserve dashed states, masks,
  brand artwork, circular objects, charts and the private lock. Keep the
  hand-drawn glyphs under the same contract (`ChatBubble`, `CrewChat`, `Agent`,
  `KnowledgeGraph`, `Skill`, `Copilot`). `ENTITY_ICONS` (`icons/entity-icons.ts`)
  gives each entity one glyph (workflow, knowledge, extension, skill,
  application, schedule, crew, agent, chat, model, folder). Tool rows read their
  family glyphs from it (`utils/toolGlyph.ts`), and the chat kinds import the same
  glyphs by name, which `chatKind.test.ts` asserts. Chat kinds are
  `chats/chatKind.ts` (chat, Crew task, branch, sub-agent, app, scheduled run, terminal, and a workflow run that
  stays dormant until the listing carries an `origin`), drawn by `ChatKindIcon`.
  ⚠ **Private is a shape, not a tint**: kind and privacy are separate axes composed
  by `chatIconFor`, and `withPrivateBadge` puts a lock badge on any kind's glyph,
  the badge in the family accent (`.br-icon-lock-badge`) over a body in the row's
  ink, so an all-private list is not a wall of coral. Tool rows use
  `utils/toolGlyph.ts`'s seven-rung ladder: specific glyphs only for Biorouter's
  own extensions (`BUILT_IN_EXTENSION_KEYS`, which `toolGlyph.test.ts` checks
  against the crates), the Puzzle for every external or installed extension
  whatever its tools are called, and the wrench for a tool nothing recognises.
  ⚠ Never change the glyph behind an export name Crew imports (57 files under
  `components/crew/` import `icons/app-icons`, measured 2026-10-11); add a new
  name instead, as `NewChat` (SquarePen) was added so `Plus` keeps meaning add.
- **Transcript actions** use 28px targets. Keep the message column steady on
  hover and keyboard focus. Leave space for the preceding tool's chevron and
  the provenance chip. The user's message, its fold and its actions share a
  right-aligned column up to 78% of the transcript.
- **Long messages fold** (`utils/messageClamp.ts`): above 10 lines *or* 600
  characters, clipped to 200px behind a fade with an expand control. The
  arithmetic is deliberately free of React and the DOM — `UserMessage.tsx` owns
  the clipping, the fade and the control and none of the thresholds — because a
  threshold you can only exercise by rendering a component is one nobody
  re-tests. It fires on length alone; there is no paste-origin signal.
- **Toasts sit in the top-right corner.** `Layout/shell.css` sets
  `--toast-inset-top` to 66px with the rail and 56px without it. Keep the
  dismiss control's full 28px target clear of window dragging.
  ⚠ **The floor is not negotiable.** Anything above `--titlebar-drag-height`
  overlaps the `-webkit-app-region: drag` rect `App.tsx` paints, and Electron
  folds drag rects in **DOM order** — the drag div lives inside App's main tree,
  *later* than the toast container — so a later drag rect eats clicks on a
  higher-z control no matter what the z-index says (issue #74). A toast's × and
  "View details" would look present and be dead. `styles/toastLayer.test.ts`.

### Keyboard shortcuts

Every chord is in `ui/desktop/src/shortcuts/registry.ts` and every menu letter in `menuKeys.ts`. The
application menu, the listeners, hints, `aria-keyshortcuts`, the ⌘/ list and
[`docs/desktop-ui/keyboard-shortcuts.md`](docs/desktop-ui/keyboard-shortcuts.md) are made from them.

- A menu item names its `action` and never spells a letter. `action={null}` means no key on purpose: an
  item that destroys with no question and no Undo. A list of values keeps typing to find.
- One owner per chord: a command with an application menu item belongs to the menu on the desktop, and the
  page listener answers the rest, and everything offered when served.
- ⚠ No Ctrl+Alt with a letter on Windows and Linux: AltGr is Ctrl+Alt and those keys type characters.
- After a change run `npm run shortcuts` in `ui/desktop`. `check:shortcuts` runs inside `lint:check`.

### A2UI interactive answers and offline figures

**A2UI** (`a2ui`, MCP server `biorouter-a2ui`) replaces Auto Visualiser. Use the
canonical name in new configs, workflows and tool calls. Preserve old chat IDs,
tool names in stored transcripts, disabled choices, tool allowlists, timeouts,
permissions and per-chat overrides. Migrate legacy settings without broadening
access. Conflicting grants take the more restrictive result. Keep client-only
sessions limited to their client’s tools. The built-in is on by default in a fresh
profile. Existing history can be read without enabling it for new calls.

- **Authoring.** Lead with the finding and usable labels, units and a text
  alternative. For an interactive answer prefer A2UI Express in assistant prose.
  Put `<a2ui>` and `</a2ui>` on separate lines around a complete view such as
  `root = DataFrameViewer(title="Desks", columns=["Floor","Count"], rows=[["North",4]])`.
  Omit Markdown fences around Express. Avoid repeating a view already returned
  by a tool. Keep the prompt short and conditional on the effective roster.
  [Worked examples and all 32 figure kinds](docs/extensions/built-in/auto-visualiser.md).
- **Local protocol.** `crates/biorouter-mcp/src/a2ui/` owns `catalog.json`,
  `express.rs`, validation, summaries and MCP transport. Keep the Rust and
  `ui/desktop/src/a2ui/` compilers and validators aligned. Compile locally to
  A2UI `1.0`, catalog `biorouter:science:v1`. Keep legacy fenced `a2ui`
  JSON Lines, object and array support. Each tag pair or fence is independent.
  Start from `root`, initialize `$/path` bindings locally and keep create,
  update and delete operations in that block. Scope state to chat, message
  and block. Never replay actions on history load or mutate stored messages.
  Enforce the shared size, depth, graph and row limits before rendering.
- **Trust.** Parse assistant prose and validated built-in display resources.
  Keep user content, examples inside code, quotes, errors and arbitrary tool
  output inert. Reject remote catalogs, links, HTML, scripts, function calls,
  credentials and automatic data sharing. Show a readable local fallback
  without logging or reflecting rejected content. An explicit gesture in a
  completed live view can prepare an editable follow-up in that chat. Preserve
  the existing draft and attachments, proof, privacy, disclosure, queue and
  send checks. Never auto-submit. Runtime permissions and elicitation use
  private host descriptors and existing handlers. An authored event or
  decision cannot authorize work. Keep streaming and read-only views inert.
- **Clients.** Desktop and served chat render local components. Human CLI and
  TUI output uses text summaries. Preserve machine-readable output. ACP projects
  text on live and history paths and supplies structured groups only after
  compatible `org.biorouter/a2ui` negotiation.
- **Five advertised tools.** `a2ui__describe_catalog` lists components or
  returns one exact schema. `a2ui__present_surface` accepts either unwrapped
  `express` source or a `messages` array, never both. It returns a text summary
  and a `ui://biorouter/a2ui/<id>` resource of type `application/vnd.a2ui+json`.
  Use Express or a direct tool call for interactive views. Inside
  `code_execution__execute_code`, nested `present_surface` yields a summary.
  Nested figure tools retain the HTML artifact handoff. A script cannot vouch
  for a structured display’s origin.
- **Full figures.** `a2ui__describe_figure` lists kinds and supplies schemas.
  `a2ui__render_figure` takes `kind` and `data`. `a2ui__render_dashboard`
  combines figures. Direct results include a Figure description and the
  separate sandboxed HTML resource. Only the host can pair that artifact
  with its card. Keep the `srcdoc` sandbox, guest and wrapper CSPs, and
  secret-key middleware. The removed `/mcp-ui-proxy` route and its middleware
  exemption must stay gone. See [artifact display](docs/desktop-ui/artifact-display-surfaces.md).
- **Figure implementation.** `crates/biorouter-mcp/src/autovisualiser/` remains
  the internal module. `mod.rs` assembles the `A2uiRouter` and its original
  eight figure implementations. `AutoVisualiserRouter` is a compatibility
  alias. `common.rs` holds shared infrastructure, `tools_extra.rs` Mermaid
  wrappers, `tools_charts.rs` Chart.js, `tools_d3.rs` D3, `tools_geo.rs`
  Leaflet and `tools_dashboard.rs` the composite report. The `tools_*.rs`
  files are `include!`d into `mod.rs`. Keep the dispatch and metadata routers
  separate. Figure tests live in `tests.rs`, `tests_extra.rs` and `tests_dashboard.rs`.
- **Shared pipeline (`common.rs`):** validate → JSON-encode safely (`js_data`
  neutralises `</script>` breakout) → `assemble` template with `{{ASSETS}}` +
  `{{COMMON}}` (the shared `templates/_common.js`: theme, palette, auto-resize,
  global error card) → base64 `ui://` blob (`finish`). Every tool also enforces
  size limits + semantic checks and returns a friendly `INVALID_PARAMS` message
  instead of producing a broken figure.
- **32 figure kinds.** The internal `figure_router` provides metadata only.
  Keep individual implementations such as `show_chart` and `render_histogram`
  off the advertised list and out of suggested calls in errors (#150).
  `FigureKind::ALL` and `figure_kinds!` pair each slug with its implementation.
  Guard both registration and actual dispatch with
  `exactly_five_a2ui_tools_are_advertised`, `every_kind_resolves_to_a_real_figure_tool`
  and `every_kind_reports_bad_arguments_against_render_figure` in `tests_dashboard.rs`.
  The canonical slugs cover charts (`chart`, `histogram`, `boxplot`, `bubble`,
  `area`, `radar`, `donut`, `gauge`), scientific plots (`volcano`, `manhattan`,
  `kaplan_meier`, `forest`), relationships and hierarchies (`network`, `sankey`,
  `chord`, `heatmap`, `treemap`, `sunburst`, `dendrogram`, `wordcloud`,
  `calendar_heatmap`), diagrams (`mermaid`, `flowchart`, `gantt`, `sequence`,
  `mindmap`, `timeline`, `er_diagram`, `state_diagram`, `class_diagram`) and
  geography (`map`, `choropleth`). A dashboard is a separate composite.
- **`render_dashboard` (combining figures):** takes `title`, `subtitle`,
  `summary`, `footer` and either `panels` or grouped `sections`, where each panel
  carries `figure.tool: render_figure` and `figure.params` with the exact
  `kind` and `data`, plus `title`/`caption`/`notes` and `width: full|half`. It renders one scrollable
  report artifact — masthead, contents, section prose, numbered figure captions,
  collapsible notes — instead of N separate artifacts the user must open one at a
  time. The server instructions tell the model to reach for it whenever an answer
  needs more than one figure.
  - Panels are rendered by calling the real single-figure tools inside
    `common::render_fragment`, which swaps `asset_html` for an
    `<!--AUTOVIS_ASSETS-->` sentinel and records which libraries the figure asked
    for (a `tokio::task_local` sink). The report stores each library's source
    **once** and its own JS splices it into every panel's `srcdoc` at render
    time; panels hydrate lazily via `IntersectionObserver`. Without this, three
    Mermaid panels would carry three 3.3 MB copies of Mermaid.
  - A panel whose arguments are invalid becomes an error card inside the report
    (naming the tool and the problem) rather than failing the whole call; the
    assistant-audience text lists every failed figure so the model can fix it.
    All panels failing *is* a tool error.
  - Panels post `ui-size-change` to the report (which grows that iframe) and the
    report reports a **capped** height to the host, so a long report scrolls
    internally instead of adding thousands of pixels to the chat transcript.
  - An embed stylesheet strips each figure's standalone chrome (its own card,
    background and title banner) so panels sit flush in the report's cards.
  - **Always inline report libraries.** A panel’s tags live inside base64
    asset/panel blobs beyond the reach of a top-level rewriter. A remote
    reference once left those figures blank ("Chart is not defined"). Dedup
    caps the cost at one copy per library. Keep
    `crates/biorouter-mcp/tests/autovis_dashboard_cdn.rs` passing.
  - Models generalise from the figure payloads, which use a single `data`
    argument, and wrap the whole report in one (`{"data": {"title": …}}`) — GPT-5.5
    does, then retries identically after a rejection. `normalize_dashboard_args`
    unwraps a `data`/`dashboard`/`report` envelope and parses stringified
    `sections`/`panels`, in the same spirit as `common::de_flexible`.
- **Offline assets.** Always embed vendored D3, Chart.js, Leaflet, Mermaid,
  styles, fonts and map data locally. Keep license notices and use the packaged
  basemap without remote tiles. `BIOROUTER_AUTOVIS_CDN` is retired and ignored,
  including when set to `1`. Never prefetch or import a stored URL. The
  `default-src 'none'` policy stays in force. HTML dumps require an explicit
  `BIOROUTER_AUTOVIS_DEBUG=1` or `true`, even in debug builds. Use synthetic
  fixtures only. Dumps at `<cache>/autovisualiser/<name>-<pid>.html` can
  contain all supplied data.
- **Historical figures.** The Electron and served clients use
  `ui/desktop/src/utils/offlineArtifact.ts` and `artifactCdnAssets.ts`.
  The CLI uses Rust’s `inline_pinned_cdn_assets`. Recognize only supported
  historical package paths, allowing their old version pins. Substitute
  vendored bytes locally before display. Keep `ARTIFACT_CDN_ASSETS` and the
  Rust legacy pins aligned. Preserve classic script and stylesheet substitution,
  the old Mermaid `/+esm` compatibility case and the local map restoration.
  Never loosen CSP for a missing library. Keep
  `crates/biorouter-mcp/tests/autovis_cdn_desktop_contract.rs` and the
  `offlineArtifact`, `artifactCdnAssets` and artifact browser tests aligned.
  [Offline display and diagnostics](docs/desktop-ui/artifact-cdn-assets.md).
- **Checks.** Retain `cargo test -p biorouter-mcp --lib autovisualiser`
  (happy paths, edge cases, escaping, lenient enum parsing), the `a2ui`
  library tests and the `a2ui_catalog` and `a2ui_authoring` integration tests.
  Exercise the shared Express corpus on both compilers. Check streaming,
  history, keyboard access, narrow layouts, text alternatives and offline
  display with an empty cache. The self-test workflow’s isolated
  `test_phases=a2ui` fixture checks a table tool call and a separate Express
  chart. Use `extensions` and `previews` for migration, trust and HTML handoff.

### Application Drafter (Biorouter applications) — agent-driven UI + export

`agent_drafter` builds **Biorouter applications**: a TypeScript front-end wired to a real
per-app agent over `GET /apps/<id>/agent`. Full design in
[`docs/agent-drafter/apps-platform-design.md`](docs/agent-drafter/apps-platform-design.md).

- ⚠ **Names (owner ruling, 2026-11-19).** A person or a model reads **Application Drafter**
  for the extension, **Applications** for the sidebar entry, its page and the Reset row, and
  **application** for the thing it builds. They replaced "Agent Drafter" and "Built apps".
  Only the label moved: the key `agent_drafter`, the tool names (`agent_drafter__create_app`),
  the in-process `appcontrol` server, the MCP server name `biorouter-agent-drafter`, the store
  `~/.config/biorouter/agent_drafter/`, the resource address `ui://agent-drafter/<id>`, the
  `/apps` routes, the `biorouter apps` subcommand and the folders `docs/agent-drafter/` and
  `scripts/agent-drafter*/` keep the old spelling, because saved configurations, per-chat tool
  overrides, transcripts and exported applications depend on them. The old label still
  resolves (`resolve_bundled_extension`), a stored one is projected to the new label on read
  (`rename_application_drafter` in `config/extensions.rs`), and a card is titled by the
  application id, not by the address host (`titleFromResourceUri`). "App SDK" and "Apps SDK"
  stay as the SDK's name, and "app" stays as the short form in the developer SDK docs and the
  model-facing tool text, which the drafter's instructions define. Never write the old names in
  new copy.

- **Apps SDK v2** — the typed two-way surface (app contract, shared state doc,
  catalog + `ui_patch`, `br.kb`/`br.model`, theme packs, archetypes, standalone
  export). Human-facing reference: [`docs/apps-sdk/sdk-reference.md`](docs/apps-sdk/sdk-reference.md)
  (every `br.*` signature, the manifest schema, the frame tables); the v2 map sits
  atop `docs/agent-drafter/apps-platform-design.md`. Partial in this build: the SDK emits
  `ui_error` frames the daemon doesn't consume, and `ui_suggest` has no MCP tool.
  Multi-agent worker profiles (`orchestration.agents` → `br.agent(name)` +
  `consult` + `ready.profiles`) are **actively landing** in this branch —
  serialized cross-profile turns (parallel is a stretch goal); treat the code as
  authoritative. New test gates: the SDK v2 harness self-test
  `node scripts/agent-drafter/ui-control-harness.mjs` (real `sdk.ts` in jsdom vs a
  mock daemon; needs esbuild + jsdom) and `cargo test -p biorouter-server --lib
  routes::apps` (frames, KB grants, provider-class routing). The test count that
  used to sit here had roughly doubled while the line stood still, so it was
  removed rather than guessed — measure it in your own run before asserting
  "pre + N".

- **The agent drives the app, it doesn't just answer in it.** A per-session
  in-process MCP server (`agent_drafter/control.rs`, injected as `appcontrol` by
  `configure_agent` exactly like `datasql`/`files`/`compute`) exposes `ui_*`
  tools — `ui_describe`, `ui_panel`, `ui_render`, `ui_chart`, `ui_graph`,
  `ui_highlight`, `ui_theme`, `ui_layout`, `ui_notify`, `ui_state`, `ui_ask`.
  Each pushes a `{"type":"ui","cmd":…}` frame down the app's own WebSocket, which
  `templates/sdk.ts` (`class UiRuntime`) applies to the DOM.
- **`ui_ask` blocks the tool call** until the browser sends `ui_reply`, so the
  agent branches on the user's answer inside one turn. That is why
  `handle_agent_socket` **splits the socket** and `select!`s over three sources
  (agent events / UI commands / inbound frames). It also made `cancel` work
  mid-turn for the first time.
- **`UiBridge` is rebindable.** `get_agent` caches one agent per session and
  `add_inprocess_server` is idempotent by name, so a reconnecting browser reuses
  the same `AppControlServer`. The `UI_BRIDGES` registry (keyed by session id)
  hands back the same bridge; `attach()` re-points it at the new socket and
  replays `ui_state`, `detach()` unblocks any parked `ui_ask`. Without this every
  reload would leave the `ui_*` tools writing into a dead channel.
- **`capabilities.ui` defaults to ON** (unlike the deny-by-default
  `files`/`data`/`compute`/`vault`): its blast radius is the app's own page.
  `{"ui":{"enabled":false}}` for a text-only app; `allow_theme`/`allow_layout`/
  `allow_ask` are individually revocable.
- **Authors expose render targets** with `<section data-br-region="results">`;
  the agent finds them via `ui_describe` and writes to `@region:results`. Panels
  need no region — the SDK always provides a `.br-dock` drawer.
- **Apps vendor their own `src/sdk.ts`**, so `manifest.sdk_hash` fingerprints the
  SDK a bundle was built from. `build_app` refreshes the vendored copy and stamps
  it; `serve_index` rebuilds on drift. The bundle also records the SDK's source
  version, so an older daemon preserves a newer SDK across rebuilds. The desktop
  ships pinned, integrity-checked esbuild beside the daemon; CLI packages stage
  the same binary. Builds publish JavaScript and imported CSS together.
- **Browser launch uses the daemon origin.** The desktop's shared-daemon proxy
  requires its secret, so an external browser cannot use that proxy's address.
  `POST /apps/{id}/launch` returns the daemon's own loopback URL and a one-time
  access link; desktop launch and managed preview use that origin. Browser-open
  failures are shown to the person. Build-chat buttons check session metadata
  before opening a tab, and show a disabled reason when the chat is gone.
- **Export is directly runnable.** `export_app` writes `manifest.json` (without
  it the daemon 404s the app), leaves the endpoint unset so the SDK derives it
  from the page origin (the desktop app starts `biorouterd` on an *ephemeral*
  port, so the old hardcoded `:3000` never worked), ships `biorouter-launch.sh` +
  `run.sh`/`run.command` (locate `biorouterd`, install, start, verify, open — no
  Node needed) and a `serve.mjs` that proxies `/apps/**` incl. the WS upgrade and
  binds loopback only. `.vault/` is excluded. The daemon's port env var is
  **`BIOROUTER_PORT`**, not `BIOROUTER_SERVER__PORT` (only the secret key uses
  the `__` form — `Settings` is a flat struct).
- **Exports have one implementation:** `agent_drafter/export.rs`. The desktop
  downloads the `POST /apps/{id}/export` zip, preserves executable modes, and
  safely extracts it into the person's chosen folder. Launcher, Full and bundled
  daemon options reach the exporter; Full filters shipped skills and privacy
  gates knowledge payloads. Exported HTML stays raw for daemon assembly, binary
  assets are preserved, and working files, secrets and build-chat ids are omitted.
  Launchers honor `BIOROUTER_PATH_ROOT` for an isolated recipient store and retain
  backups before replacing installed contents. Full launchers start or reuse the
  authenticated daemon before importing knowledge archives through its existing
  multipart API. Import receipts prevent duplicate imports on retries; only
  matching app declarations are rebound to allocated knowledge ids. Payload
  consent and archive privacy/owner floors remain enforced.
- **App pages require a document navigation** on browser credentials in a secure
  browser context (loopback or HTTPS). Plain HTTP on a network address refuses
  app surfaces and the secret-bearing serve shell, because Fetch Metadata and
  opener protections do not apply there. Forwarded HTTPS on a network host also
  requires browser-controlled Fetch Metadata, so a spoofed proxy header alone
  cannot bypass that refusal. Authored inline scripts and handlers run under a response-specific CSP;
  runtime-injected handlers remain blocked. Figure frames have a separate policy
  and are admitted by the desktop preview only as the same app's subframe.
  Deleting an app retires its sockets and tokens; a replacement has a new
  `app_uid` and a separate durable conversation. Per-app origins and private-app
  classification remain the separately documented platform followups.
- **Tests:** `cargo test -p biorouter-mcp --lib agent_drafter::`,
  `cargo test -p biorouter-mcp --test ui_example_apps`,
  `cargo test -p biorouter-server --lib routes::apps`. Browser-level:
  `scripts/agent-drafter/ui-control-harness.mjs` (mock daemon, real SDK) and
  `ui/desktop/scripts/appcheck/check-ui-app.mjs` (real agent; asserts `ui` frames
  arrive). Examples: `scripts/agent-drafter-apps/examples/ui/` +
  `install-examples.sh`.

### The library pages

Skills, Extensions and Workflows share `components/library/LibraryPage.tsx`.
Keep independent routes, item types and permission checks. Separate **Yours**
(Personal, Local and built-ins) from **Marketplace**. Keep search local. The
library matches every query term, while agent catalog search has its own ranking.
Show a saved or bundled catalog's offline status. Keep privacy badges, credential
entry, source checks, install confirmation and permanent removal warnings in the
flows owned by each page.

### Skills: one catalog, one importer (#113, #115)

Two rules govern every skill surface, and both replaced a set of parallel
implementations that had drifted. Reference:
[`docs/extensions/skill-catalog.md`](docs/extensions/skill-catalog.md) and
[`docs/extensions/skill-packages.md`](docs/extensions/skill-packages.md).

**The daemon owns the catalog, and nothing else scans.**
`crates/biorouter/src/agents/skill_catalog.rs` enumerates the roots *with
provenance* (`roots()` — the ONE definition; `SkillsClient::get_default_skill_directories`
is its paths-only view), discovers skills, derives bundles from the discovery
result, and composes machine-wide with per-session state in `compose_state` —
which `skills_extension`'s own filter also calls, so the model's view and the
interface's switch cannot disagree. Served over `GET /skills/catalog`; the
renderer's `loadSkillsFromDirs`/`ALL_SKILL_DIRS` scanner is **deleted**, and
Skills, the composer picker, the `@`-mention list and the workflow picker all
read `useSkillCatalog`.

- **The catalog is a process-global snapshot every `SkillsClient` reads
  through**, not a constructor-time map, so a skill installed mid-conversation
  is loadable in that conversation. Staleness = the root set (an extension
  install *adds a root*) + the mtime of every root and every **bundle**
  directory (creating `<bundle>/<child>/` bumps the bundle's mtime, not the
  root's). ⚠ mtime has a one-second window; in-process writers must call
  `skill_catalog::invalidate()`/`refresh()` rather than rely on it.
- **Per-chat state is `workspace_skills/v1` on the session row, never
  `skills-config.json`** — that file is machine-wide and shared with
  `biorouter skill enable/disable`. `POST /skills/session` persists first and
  reads the catalog back *after* the write, so the interface renders confirmed
  state; a refusal restores the previous catalog and raises an **error** toast.
  Precedence: skill `add` > skill `remove` > **bundle** `add` > bundle `remove`
  > machine-wide. The bundle arms are load-bearing — without them a per-chat
  bundle toggle writes a name no skill matches.
- ⚠ **A refreshed catalog is not an enabled skill, and an install must not say
  it is.** Both install handlers hard-coded `"usableInThisConversation": true`,
  so a package reinstalled into a chat that had switched it off was announced as
  ready and then filtered out of every model-facing list. The answer is composed
  by `SkillCatalog::view`, never re-decided — and the obvious hand-rolled test
  ("is this name in `over.remove`?") is wrong for exactly the case that matters,
  because a per-chat **bundle** toggle persists the bundle's name and no
  member's. Reading the post-install catalog rather than the `ImportPlan` also
  settles which shape landed: installed `individual`, the components have no
  bundle, so a revocation naming the bundle genuinely stops applying.
  `session_skills::forget` prunes on uninstall, but that is hygiene, not the
  fix: another chat may hold the same revocation, and `workspace_set_tools`
  writes overrides into sessions other than the caller's, so no prune on any
  remove path can ever be complete.
- ⚠ `CatalogSkill.builtin` answers "did Biorouter put this here?", and
  `CatalogBundle.builtin` answers it for a bundle **row**, which is a different
  control over a different directory. That second field is defence in depth —
  the one shipped bundle is a Context and `pickerBundles` strips Contexts before
  a row renders — so do not mistake it for the thing that closes the
  delete-succeeds-then-reverts hole; that is `refuse_shipped`, below. The
  hand-synced `skillUtils.BUILTIN_SKILL_NAMES` copy is gone; `contexts.test.ts`
  now asserts it has not come back. The single refusal that makes "no seeded
  skill can be deleted" true on **every** surface — GUI Trash and
  `biorouter skill remove` alike — is `refuse_shipped` in
  `skill_package/install.rs`, scoped to Biorouter's own skills root and called
  from **both** `remove` and `install`. ⚠ Guarding only `remove` is worse than
  guarding neither: an install that shadows a shipped name renames the seeded
  directory aside and deletes it, the seeder then writes `SKILL.md` back inside
  the user's package, and `remove` refuses to uninstall the result.
- **A Context row may name a bundle, not a skill.** The four knowledge-format
  skills plus `update-soul` are seeded into `<skills root>/knowledge-bases/` and
  offered as *one* switch, "Knowledge". Three consequences, each of which was a
  bug in the shape it prevents: `compose_state` and `enabled_skill_entries` test
  a skill's **bundle** against the hidden-Context set as well as its own name
  (`skills_extension::context_ids` is the list, and it holds `KNOWLEDGE_BUNDLE`,
  not five skill names); the renderer's filters take the bundle too
  (`isContextSkill(name, bundle)`, `isContextBundle(name)`, and the shared
  `pickerBundles(view)` that the composer, the `@`-mention list and the workflow
  picker all read); and every surface that enumerates *directory entries* rather
  than skills — `count_user_skills`, the CLI status line — must ask
  `is_shipped_entry_name`, because `is_builtin_skill_name` does not know the
  bundle directory and reads it as one skill the user installed.
  ⚠ `ensure_soul_skill` and `ensure_builtin_skills` both **move** — not delete
  — the flat directories a pre-bundle install left behind, and both do the move
  *before* seeding. Two reasons, and flattening them is how the first draft got
  it wrong. Relocating at all is not tidiness: discovery keys by frontmatter
  `name`, so a flat copy and a bundled copy are two candidates for one map key
  and `read_dir` order decides. Moving rather than deleting is because the
  seeder writes exactly one file per skill, `SKILL.md` — every *other* file in
  that directory is a supporting file the user may have put there, which
  `find_supporting_files` serves to the model, and which `remove_dir_all` would
  take with it. A failed move leaves the old copy alone: a duplicate row is
  visible and fixable, a deleted file is not.

**One import pipeline** — `crates/biorouter/src/agents/skill_package/`, reached
from Add Skill (URL or `.zip`), the marketplace, the `importSkillPackage` MCP
tool, `biorouter skill install <path-or-url>`, and `/skills/packages/*`. The two
depth-counting archive parsers in `routes/shell.rs` and `commands/skill.rs` are
deleted, not kept in step.

- **Metadata beats shape**, and the ladder **merges** rather than picking one
  rung: `biorouter-package.json` → `.codex-plugin/plugin.json` →
  `.claude-plugin/plugin.json` → `skills-manifest.json` → structure. HyperFrames
  ships all three plugin files and only the Codex one carries `skills`.
- **A shared name prefix is never the detector** — `media-use`, `slideshow`,
  `product-launch-video` and `faceless-explainer` carry none — and every
  component keeps its declared name exactly.
- **Ambiguity is a question**: components loose at an archive root with no
  manifest could be one package or a zipped folder, so the plan says so and
  install refuses until answered. A named parent directory is not ambiguous, and
  neither is a manifest. Over HTTP the question is a **200** `needsChoice`, not
  a 4xx — an agent seeing an error retries instead of asking.
- **A partial write never lands**: staged in a sibling directory, verified by
  reading the tree back, swapped in with two renames.
- ⚠ **Run the live test after touching `manifest.rs` or `plan.rs`:**
  `cargo test -p biorouter --test skill_package_live -- --ignored`. It downloads
  the real HyperFrames repository. A complete synthetic fixture matrix passed
  while **three** real defects survived — `skills-manifest.json`'s `skills` is a
  *map* not an array (which failed the whole document and refused the import),
  the display name lives in the plugin manifest's `interface` block, and package
  identity was resolved before the single-skill collapse. A fixture is a
  statement about what you *think* the world looks like.
- **One function writes, under one lease.** `skill_package::install_in` is the
  only code that replaces a folder in a skills root, and it holds that folder's
  lease (`skill_package/lease.rs`); `remove` takes the same lease. An update
  that races a person's install or removal loses, never the person.

**BAAM skills update themselves; nothing else is touched.** Reference:
[`docs/extensions/skill-updates.md`](docs/extensions/skill-updates.md). A skill
installed from BAAM (Marketplace, Add skill with a BAAM address, the agent tool, the
CLI, or a copy whose digest BAAM publishes) gets `.biorouter-receipt.json`, and
the engine (`skill_package/update.rs`) compares its digest with the declarations'
`skills` map and applies a newer release with a backup in `skill-backups/` beside
the root. The version only blocks a downgrade. A copy the person edited is held
and named once per surface (Update, or Keep my version). A folder from before
receipts is adopted only on positive evidence that it is BAAM's, with a backup;
a person's own skill and any other root are never touched; a retired skill keeps working,
and a superseded one switches replacement first, then becomes its stub. An
interactive `biorouter session` makes the daemon's run in process, but only at
the daemon's cadence (`update::scheduled_run_due`, from `lastApplyingRun` and the
claim in `state.json`). Neither moves a skill folder while a turn of its own process
runs: a run looks again immediately before each move (`InstallOptions::turns`) and
leaves the rest for when the turn ends. ⚠ It cannot see a turn in another Biorouter
process. ⚠ The
person routes (`/skills/updates/check-selected|apply|settings|restore|backups/delete|notices/claim`) ask what
package removal asks (`shell::package_removal_allowed`; SD-21 on `serve`), and
`updateSkills` is withheld wherever no person can approve it.

**An ordinary Update is a check.** Pass a nonempty list of install folder IDs
to `POST /skills/updates/check-selected` for Update or Update all. Revalidate
managed automatic updates under the lock and protect edits at the lease. Leave
unselected folders, adoption, switches and the global cadence alone. Never
fall back to `/check` or `/apply`. The latter approves edits and an empty
selection there means every waiting item. Use Apply only for an explicit
decision on the reviewed item. See [selected checks](docs/extensions/skill-updates.md#checking-selected-folders).

Tests: `cargo test -p biorouter --lib -- skill`,
`cargo test -p biorouter-server --lib -- routes::skills`,
`cargo test -p biorouter-cli --lib` (**the isolated `HOME` is no longer needed** — run it
plain. `crates/biorouter-cli/src/test_sandbox.rs` points `BIOROUTER_PATH_ROOT` at a
throwaway dir in a `#[ctor]`, before `main`, and freezes `Config::global()` and the session
store's root there, so the DEFAULT invocation — what a developer types, and what an
editor's test runner emits — reaches nothing real. Measured on this machine: a plain
`cargo test -p biorouter-cli` is 503 passed in 35s with `~/.config/biorouter` and
`~/.local/share/biorouter` byte-for-byte unchanged, where the same command on `main` at
5a404ecd wrote `<HOME>/.config/biorouter/config.yaml`.

⚠ If you prefix ANY cargo command with `HOME=$(mktemp -d)` for some other reason, keep both
`CARGO_HOME` and `RUSTUP_HOME` pointing at the real ones as LITERAL paths. Cargo and rustup
both derive their homes from `$HOME`, so a bare `HOME=$(mktemp -d) cargo test …` loses the
crate registry and dies with `error[E0463]: can't find crate for \`biorouter\``. That
surfaces as **rc=101 with zero failing tests**, which reads as a flake rather than as
nothing having compiled — and a harness that greps for `test result:` reports the
PREVIOUS build's count. And **do not write `CARGO_HOME="$HOME/.cargo"` in the same
command**: this line said exactly that until 2026-09-01 and it is wrong in zsh, because the
assignments are applied left to right, so `$HOME` expands to the **new temp dir**, not the
real one. The failure is not an error — it silently redirects `RUSTUP_HOME` as well, so
cargo re-downloads the whole toolchain and every target recompiles from scratch (measured:
`installing component 'rustc'` mid-run, and 11m38s for a single crate that normally takes
seconds). Use literals:

```bash
HOME=$(mktemp -d) CARGO_HOME=/Users/wgu/.cargo RUSTUP_HOME=/Users/wgu/.rustup cargo test -p biorouter-cli
```
), and `cd ui/desktop && npm run test:run`.

### Workspace control (several conversations at once)

Workspace control (BR-71) is the agent's tool surface over *other* conversations:
running several chats side by side, delegating to subagents you can watch, and
reaching into another chat to read it, steer it, or fix its setup. User-facing
guides: [`docs/agent-loop/workspace-control.md`](docs/agent-loop/workspace-control.md)
and the per-tool reference
[`docs/agent-loop/workspace-control-tools.md`](docs/agent-loop/workspace-control-tools.md);
delegation is covered by [`docs/agent-loop/subagents.md`](docs/agent-loop/subagents.md)
and the capability itself by [`docs/extensions/built-in/workspace.md`](docs/extensions/built-in/workspace.md).

- **The `workspace` capability** (represented internally by the legacy platform-extension type) —
  `crates/biorouter/src/agents/workspace_extension.rs`, registered
  **`default_enabled: true`** (`agents/extension.rs:93`, pinned by
  `workspace_is_a_default_on_capability_granting_its_whole_surface`). ⚠ This line said
  `false` until 2026-09-01, and `workspace_extension.rs`'s own module doc still does —
  grep the registry, not the doc. It ships ON as a capability (#76) and grants the FULL
  surface (`available_tools` empty), including reading and steering other conversations.
  The delegation gate excludes it by name so it cannot satisfy condition 5 by itself.
  Supporting modules: `agents/workspace_inspector.rs`,
  `agents/workspace_summary.rs`, and `crates/biorouter/src/workspace_services.rs`
  (the shared service the extension and the HTTP layer both call).
- **HTTP surface:** `crates/biorouter-server/src/routes/workspace.rs`.
- **CLI parity:** `crates/biorouter-cli/src/commands/workspace_parity.rs` — the
  terminal reaches the same capabilities the GUI tabs expose.
- **Subagent delegation:** `agents/subagent_tool.rs`,
  `agents/subagent_execution_tool/`, `agents/subagent_handle.rs`.
- **Which model a subagent runs on** (owner, 2026-11-11): a provider or model the spawn names, else
  the default worker model (`BIOROUTER_WORKER_PROVIDER` / `BIOROUTER_WORKER_MODEL`, both or
  neither; `agents/default_worker.rs`, Models > In use > Default worker model), else the chat's
  model. Every child, the default's included, passes the one `subagent_tool::judge_child`
  (R4, DR-19, DR-31), and a default those rules refuse runs the child on the chat's model with a
  note to the parent; it never fails a spawn. It replaced lead/worker mode: `providers::create`
  builds no composite from `BIOROUTER_LEAD_*` any more, `config::retired_lead_worker` carries a
  saved setup across at the start of `biorouterd` and the CLI (lead becomes the chat model, worker
  becomes the default worker), and only a chat SAVED as a pair still restores as
  `LeadWorkerProvider`.
- **What a subagent starts with** (owner, 2026-11-13): its chat's live roster
  (`Agent::get_extension_configs`, so a per-chat capability switch carries over) and a copy of the
  chat's `workspace_skills/v1`, stamped on the child's row at birth. The spawn's `add_extensions`,
  `remove_extensions`, `add_skills` and `remove_skills` change that for one child
  (`subagent_tool::resolve_child_extension_changes`, `resolve_child_skills`). An add the chat does
  not hold takes the one agent enable gate, `extension_enable_refusal`, on the spawning call's
  admitted capability, and every add still passes `judge_child`'s tier filter. `extensions`
  narrows by key or by the label a person sees (`names_extension`, the rule the adds use). A
  spawn `preset` (`no_tools`, `only_extensions`, `read_only`; `agents/subagent_presets.rs`) runs
  last in `judge_child`, only removes, never moves the tier, and is held by one `ToolClamp` on
  the child's `ExtensionManager`, which seals it and refuses at its dispatch every tool outside
  the clamp ([subagents.md](docs/agent-loop/subagents.md#presets-a-reviewer-an-allowlist-a-verifier)).
- **GUI tab/pane layer:** `ui/desktop/src/components/chatGroups/`.

**The delegation gate** (`Agent::subagents_enabled`, `agents/agent.rs`) has
**five** conditions. The generic `subagent` tool is offered only when all of them
hold:

1. `subagent_tool_enabled` — applications with declared worker profiles set
   this false, so `consult` stays the one delegation mechanism.
2. **Completely Autonomous** mode (`BioRouterMode::Auto`).
3. The bound model's name does **not** start with `gemini`.
4. The session is not itself a `SessionType::SubAgent` — a subagent cannot spawn
   its own.
5. **At least one non-injected extension is loaded**
   (`ExtensionManager::has_non_injected_extensions`).

⚠ **Condition 5 is the one that gets missed, and it is deliberately
self-excluding.** `ensure_spawn_extension` puts `workspace` into the extension
map, so counting it would make one turn's `true` the reason for the next turn's
`true` — an agent that removed its last real extension would keep delegating
forever off a grant it derived from itself. The default-on `decisions`,
`dictionary` and `browser` platform extensions are not counted either (`is_not_counted_by_the_delegation_gate` in
`extension_manager.rs`): each is on in every chat, so counting it would enable
delegation everywhere by itself. The consequence to recognise: a chat
with **every** extension disabled has no `subagent` tool, which looks exactly
like a registration bug and is not one.

If the tool is missing, check all five before suspecting registration.

⚠ **The gate lives in the agent's turn loop, so the HTTP API cannot be used to
test it.** Three separate attempts to exercise it over HTTP all measured nothing,
each for a different reason, and each looked like a working probe:

- `GET /agent/tools` lists what the **ExtensionManager** holds. The advertising
  gate is applied by the agent when it builds the model's tool list, so
  `workspace__subagent` appears here even in a session where delegation is off.
  Its presence is not evidence the model was offered it.
- `POST /agent/call_tool` goes straight to `ExtensionManager::dispatch_tool_call`
  and never passes the `is_spawn_tool_call` check at `agent.rs:3847`, so a spawn
  invoked that way is not refused whatever the mode. That route asks only the
  daemon secret, not `X-User-Action`; this line said it needed both until PR-33
  of local dictation corrected it. A Crew-scoped chat is the one case that also
  asks `session_reach` and Crew's tool grant (`call_tool` in `routes/agent.rs`).
  It dispatches as `CallCapability::public_enforced()`, so privacy **Gate C still
  applies** to it and the privacy barrier is intact, and
  `call_tool_boundary_refusal` refuses managed-denied tools, tool access to global
  memory and the session store, knowledge base deletes, and
  `dictionary__add_terms` and `dictionary__remove_added_terms` before dispatch.
  Crew's person tools (`crew__read`, `crew__change`) are refused there in every
  chat (`direct_person_tool_refusal`), because their approval cards need a turn,
  and any `crew__` tool on a Crew-scoped chat (`direct_crew_tool_refusal`).
  What is bypassed is the model-facing capability gate, not a privacy one. Do not
  "fix" this by duplicating the gate into the route without first deciding
  whether a caller who holds the secret and calls the tool deliberately should be
  bound by a gate that exists to constrain the *model*.
- Condition 2 reads `self.config.biorouter_mode`, a **snapshot taken when the
  Agent was constructed**. Flipping `BIOROUTER_MODE` through `/config/upsert` on
  a running daemon does not reach an agent that already exists, so a live-toggle
  probe reports "no change" even where the gate is wired correctly.

Test the gate where it is: the unit tests in `agents/agent.rs`
(`subagents_enabled_injects_the_workspace_extension_with_the_spawn_tool_only`,
`an_explicit_workspace_entry_still_hides_the_spawn_tool_when_delegation_is_off`,
`subagents_disabled_injects_nothing`), via
`cargo test -p biorouter --lib -- subagent` (**198 tests, measured 2026-09-12** — this
line said 102 for long enough that a "pre + N" assertion against it would have read a
shortfall of ninety-six as a pass; re-measure rather than trusting the figure, which
moved 197 → 198 between this line being written and the branch carrying it landing).

### Steering a running turn

A steer (`POST /interrupt`, "Add this message to the current turn") is accepted into the agent's
soft-interrupt queue and must always reach the loop or be stored as unanswered. Reference:
[`docs/agent-loop/steering-a-running-turn.md`](docs/agent-loop/steering-a-running-turn.md).

- **The queue opens before the prologue and closes only at the commit point.** The runner
  (`workspace/turn.rs` `prepare_turn`) opens it before the extension wait; the loop drains it
  immediately before the `break` that really ends a turn (`commit_turn_exit_or_continue`), never
  before the done gate, self-critique or Stop hooks. A `409` names its reason
  (`no_turn` / `not_accepting_yet` / `turn_closing`); the 403 shapes are untouched (SD-11).
- **A steer leaves the queue only after its row is stored** (`consume_soft_interrupts_at_boundary`,
  `land_live_ack`), and every row a turn carries past an ending that did not read it is marked
  `steer_outcome: unanswered`. A steer the person typed resets `max_turns` / `max_tool_calls` /
  the stall stop; a spend cap does not.
- ⚠ **Every new wait in the reply loop needs a steer arm, and it goes in a `Box::pin`'d helper**
  (`next_batch_wake`, `next_gate_wake`, `next_approval_wake`, `open_provider_or_steer`,
  `next_native_supervision_claim`). State lives on `Agent` — `loop_phase`, `live_acks`,
  `turn_exit`, `steer_arrivals` — never as generator locals (the stack cliff). Several waits can
  listen at once, which is why they use the `steer_arrivals` watch and not `notify_one`.
- **The renderer owns a steer until the daemon answers** (retry with one idempotency key), retires
  its chip by message id, treats every frame including `Ping` as a heartbeat, and reconciles a
  silent or orphaned running state with `/agent/resume`.
- **Observers are capped at two** (`MAX_LIVE_OBSERVER_STREAMS`): 2 observers + 2 renderer
  long-polls + 1 `/reply` must leave one of Chromium's six connections free.
- Tests: `cargo test -p biorouter --test steer_always_lands`, the three stack-margin binaries
  (`soft_interrupt_agent_loop`, `turn_abort_tests`, `subagent_delegation`), and
  `ui/desktop/src/hooks/chatStreamStore.steerLands.test.tsx`.

### Settings registry (changing settings from a chat)

**Settings is one page.** Keep Appearance, Chats, the full Privacy disclosure
and Reset visible outside Advanced. Desktop adds controls for this computer.
Preserve platform and policy gates. Advanced opens for a deep link, including
legacy chat and app keys. Preserve old DOM targets and redirects to Models.
The links in New chats start with take people to page-specific capability
controls. Align the registry's locations with those pages. See [the v16
guide](docs/desktop-ui/v16-design.md#settings-and-models).

**Open tabs automatically** in Chats represents two stored booleans. Keep
`WORKSPACE_ANNOUNCE_ONLY` authoritative for Never, even for an explicitly
requested tab. With it off, `BIOROUTER_WORKSPACE_OPEN_SUBAGENT_TABS`
distinguishes Always from Not for subagents. Preserve the write order and
reread both keys after a partial failure.

A chat reads and changes Biorouter's own settings with the default-on `settings` capability
(`settings__read`, `settings__change`; `agents/settings_extension.rs`), all of it driven by one
registry. User guide:
[`docs/agent-loop/changing-settings-from-a-chat.md`](docs/agent-loop/changing-settings-from-a-chat.md);
tool reference: [`docs/extensions/built-in/settings.md`](docs/extensions/built-in/settings.md).

- **One hand-edited file.** `crates/biorouter/src/settings/registry.json` is compiled in
  (`REGISTRY_JSON`, `include_str!`), every struct denies unknown fields, and `Registry::problems`
  is census 1. 261 settings in 17 areas, measured 2026-12-08. `npm run settings-registry` in
  `ui/desktop` (`scripts/generate-settings-registry.mjs`) writes
  `ui/desktop/src/settings/registry.generated.ts` and `docs/configuration/settings-reference.md`;
  `check:settings-registry`, inside `lint:check`, fails while either is stale. Never hand-edit
  the two outputs. Every configuration key the code reads is an entry or a line with a reason in
  `settings/unregistered.rs` (census 2).
- **The tier is computed, never stored.** `settings/policy.rs` `tier_for` decides each move from
  the entry's class (C, V, P, $, X, D), its rule and the live before and after, first match wins:
  a pointer to another tool, then held, environment, refused, an environment shadow and a missing
  store (all Refused), an administrator's lock, then the person's own (class D, actions, rule
  `person`, and any capability or destination configuration key), then the rule by direction,
  where a direct move of a record becomes a card wherever that record's own HTTP door would ask
  the person (`door_asks_person`: a chat is never weaker than its door), and last ACP, which may
  only make cosmetic changes or tighten (O-8; a capability switched off counts as tightening, and
  an ACP host's reads say which way a change can go). Ranks: Direct 0, Card 1,
  CardAndOsAuth 2, Delegated or Person 3, Refused 4. A card tier where no card can be shown (ACP,
  a keyless `serve` page) or no OS sign-in exists is refused there, not downgraded. Undo and the
  journal never feed it: an Undo is decided again from the live value.
- **The golden table is the brake on a careless registry edit.**
  `settings/golden_tiers_tests.rs` (census 5) is written by hand and never reads the JSON, so an
  edit that inverts a direction or demotes a class fails it; a new P, $ or X entry needs a row
  (`every_sensitive_entry_has_a_golden_row`). `.github/CODEOWNERS` asks the owner's review on
  both files. P, $, X and D entries are never plainly `direct` (census 6) except the capability
  defaults the owner made direct both ways (O-3, `DIRECT_BY_OWNER_DECISION`); turning the
  dictionary capability on still asks.
- **Three hosts, first install wins.** `SettingsHost` (`settings/host.rs`) is installed once per
  process into a `OnceLock` (`host::install`; tests use the task-local `with_host_for_tests`,
  never `install`): the daemon's (`routes/settings_tools/mod.rs` `host`, from
  `commands/agent.rs`, with every record, chat store and the window channel; `main` is false on a
  `serve` daemon), the terminal's in-process one (`settings::terminal::terminal_host`, only for
  an interactive `biorouter session` on a tty that is not a scheduled run), and ACP's stdio one
  (`acp_host`, cards off; the WebSocket transport installs none). A second `install` is silently
  ignored, so a process that installs the wrong host first keeps it.
- **The window channel** (`settings/window.rs`). Settings stored in the window (`app_window`) or
  the desktop's main process (`main`) are applied by an open window through the control's own
  function (`ui/desktop/src/settings/appliers.ts`, census 14), never by the daemon. A change goes
  out as a `CatalogChanged.settings` delta carrying its change id, the before the card showed and
  a 4 s expiry (`EXPIRY`); the host waits 5 s (`WAIT`) for the first applied answer, and a window
  counts as open only with a snapshot under 60 s old (`FRESH`). With none, "No Biorouter window
  answered; nothing changed." comes back before any card. Windows answer with
  `PUT /settings/client-state` (`routes/settings.rs`), which needs the user-action proof or, on a
  keyless `serve`, the served person (SD-23); a chat-scoped answer asks `reach_chat`, and
  `check_report` refuses the whole report for a client id outside 8 to 64 characters, more than
  32 answers or 64 snapshot values, or a snapshot naming an entry that is not `reportable`.
- **The journal and Undo** (`settings/journal.rs`). `<state>/settings/changes.jsonl`, 0600,
  newest 500 kept, written by every process that holds a host under an `fs2` lock on
  `changes.jsonl.lock`; `claim_undo` makes one change's Undo single-shot across processes. The
  tool row's Undo is `POST /sessions/{session_id}/settings/changes/{change_id}/undo`: the
  user-action proof makes the click the approval (`UndoBy::ToolRow`), a keyless `serve` page may
  only make a direct reverse (`ToolRowWithoutProof`), and the chat's own `undo` is
  `UndoBy::Chat`, which raises a card like any change. History is the calling chat's lines only.
  The menu bar icon a Dock hide turns back on (`keep_one_icon`) rides the hide's plan and card,
  and its journal entry records `follows: <hide's change id>`, so the hide's Undo reverts both.
- ⚠ **A window value is never written by the daemon.** It lives in the window's storage or the
  main process's `settings.json`, and only its owner's function applies it with its side effects
  (the theme provider writes both appearance axes and paints the document, main's IPC keeps the
  menu bar and Dock pair from both going off), so a raw store write would leave open windows
  drawing the old value. Appliers never broadcast: every window receives the delta and applies it
  itself. `a_delta_no_window_owns_is_refused_unpublished` keeps the channel to window-owned
  entries. A window that answers `already` for a main-owned value still re-reads its own
  Settings rows, because another window's write through main is why it already holds it.
- **Search ranks the default for every chat above this chat's own value** unless the query
  names the chat ("this chat", "this conversation", "current chat"; `settings/search.rs`
  `lift`, over the pairs in `CHAT_DEFAULTS`). With the chat named, this chat's value ranks
  first. Nothing is removed, and this chat's line names its default (`scope: only this chat; for
  every chat use ...`, `render::scope_text`). A new `this_chat` entry goes in `CHAT_DEFAULTS` or
  the test's `CHAT_ONLY`, or `a_chats_own_value_ranks_below_the_default_unless_the_query_names_this_chat`
  fails. Effort is thinking depth and reply speed only ("faster replies"); quiet, less output and
  shorter replies are `terminal.tool_output`, and a query asking for less (`ASKS_FOR_LESS`) never
  lists a `HIDES_NOTHING` entry (tool streaming, effort) unless it says that entry's own words.
  An Advanced entry matched only by its id ranks below every other hit (preview 7, E27). Ties in
  `rank` (shared with the marketplace, so never re-weighted for settings) break toward an entry
  whose label, words or help matched over one matched only by its id, then toward one outside
  Advanced. A keyed family is one hit with its matched keys best first (`Hit::keys`,
  `key_score`; a key matched only by `GENERIC_KEY_WORDS` is dropped), and its line leads with
  the best key's address and level, `id[key] | Label = level | also matches: ...`, or
  `id[<tool>]` with no key: a bare family id read as one setting for every tool (preview 7,
  E04). `MODE_ONLY` families (Smart approval tool permission) say their mode and rank below the
  tool permission outside it, unless the query says their word ("smart"). `EVERY_TOOL` phrases
  put `approvals.mode` first, and the keyed refusal in `host.rs` names it. A cut search ends with a line counting the rest and naming the
  areas holding them (`total`, `more_in`), and a query that is only an area's name is that
  area's listing (`area_named`), preview 6.
- ⚠ **A snapshot never carries a sensitive value.** `reportable` excludes `sensitive_value`,
  person and delegated entries, held entries and chat-scoped ones, and a daemon-owned delta
  carries no value at all (a window re-reads it), so nothing secret rides the catalog feed
  (`a_report_naming_what_a_window_may_not_report_is_refused`,
  `the_client_snapshot_never_carries_a_sensitive_value` in `settings_window_channel.rs`).
- ⚠ **Capability and destination keys are never written by settings.** They move a chat's
  privacy tier or where a key is sent (`privacy::CAPABILITY_CONFIG_KEYS`), so both write gates
  refuse them for the agent and for an approved card alike, and no entry may read one unless it
  is the person's or refused (`capability_and_destination_keys_are_never_written_by_settings`,
  in `census_tests.rs` and `floor_tests.rs`). Settings never calls the HTTP upsert route either
  (`settings_never_calls_the_http_upsert`): it writes through the owners' own functions behind
  the host's gate.
- ⚠ **A new reader of the approval mode fails census 11** until it has a row saying what a
  written mode does to it (`every_reader_of_the_approval_mode_is_classified`,
  `config/biorouter_mode/reader_census_tests.rs`), because the approval card's reach ("this chat,
  new chats, N scheduled runs") is built from that table. `Agent::set_mode` is the only door to a
  chat's `ModeCell` (`only_agent_set_mode_changes_an_agents_mode`); the daemon's host calls it for
  the calling chat only, so other open chats keep their mode (O-4), and the Settings page, which
  writes `BIOROUTER_MODE` alone, moves no open chat.
- **A row no reader honours is removed, not held.** `held` still exists for a row waiting on its
  first live check, but none is held: Tool call details (`display.tool_call_details`,
  `response_style`) was removed on 2026-12-08 (O-7) because nothing had read it since
  `9dcee424f` (2026-09-21) made the transcript decide its own disclosure.
- **Tests:** `cargo test -p biorouter --lib -- settings:: config::biorouter_mode
  agents::settings_extension` (registry, policy, golden, census, window, journal, host, floor and
  the approval-mode censuses; census 9 pins the two tool descriptions byte stable, and
  `the_settings_tools_fit_in_613_tokens` holds the instructions plus both tools under 613
  tokens, their measured size (612 without cards) since preview 7: DESIGN's 480 plus the 101
  the instructions grew when they began to reach how the assistant works and resetting data,
  5 more for the vague-request sentence and 41 for the quiet question and the advanced rule), `cargo test -p biorouter-server --test settings_tools --test settings_window_channel
  --test settings_undo_route --test settings_privacy_card` and the keyless binaries
  `settings_no_user_key`, `settings_undo_no_user_key`, `settings_client_state_no_user_key`,
  `settings_records_no_user_key` (each its own binary: the user-action digest is a process-global
  `OnceLock`), `cargo test -p biorouter-cli --test settings_in_process`, `cargo test -p
  biorouter-acp --test settings_acp`, and in `ui/desktop` `npx vitest run src/settings` (census
  12, 13, 14 and 16; `settingsLive.browser.test.tsx` runs in the browser project).

### Browser access (`biorouter serve`)

`biorouter serve` (alias `headless`) starts `biorouterd`, points it at the built interface and
prints a URL. The daemon serves the SPA **on its own origin**, so nothing is proxied. This
replaced a standalone `biorouter-headless` binary and its Linux tarball, both deleted
2026-08-23; release assets went 11 → 10. Design and reasoning:
[`docs/deployment/serve-decisions.md`](docs/deployment/serve-decisions.md) (the `SD-n` records),
[`serve-architecture.md`](docs/deployment/serve-architecture.md),
[`browser-access.md`](docs/deployment/browser-access.md).

- **The person in the served page sets up providers; a secret-only caller still cannot** (SD-18,
  owner ruling 2026-11-14, superseding SD-1 in part). `commands/serve.rs` still spawns the daemon
  with `Stdio::null()`, so no proof-of-user digest exists, but `auth::provider_choice_proof`
  admits a request carrying the served document's `HttpOnly` cookie AND browser Fetch Metadata
  from a same-origin page script (`Sec-Fetch-Site: same-origin`, mode `cors`, dest `empty`) on a
  keyless daemon whose launcher promised no key. It is read ONLY by the provider routes
  (`/config/upsert|remove` capability and destination gates, `/config/set_provider`,
  `/config/check_provider`, custom providers, `/privacy/disclosure/ack`); every other proof-backed
  control still asks `user_action_proof`, and `/agent/update_provider` does not read it, so an
  open chat keeps its model in a browser. After an admitted write, SD-12's pin takes the value
  the ROUTE wrote (`launch::adopt_person_choice`, never a re-read of `config.yaml`) and SD-10's
  standing follows the new tier (`auth::adopt_served_operator_capability`). `/config/set_provider`'s
  write half, `write_default_provider`, adopts nothing, and `only_the_provider_routes_adopt` holds
  adoption to upsert, remove and set_provider. The page asks
  `GET /config/provider_setup` first; `utils/providerSetupAccess.ts`'s `providersAreHostManaged()`
  is what provider controls ask (not `isBrowserSurface()`), and it fails closed. Residual,
  accepted: a shell that reads the token from the daemon's environment and forges the headers
  with `curl` gets through (the owner's 2026-09-29 ruling on local forgery). Tests:
  `cargo test -p biorouter-server --test provider_setup_no_user_key` (its own binary: the digest
  and the served operator are process-global `OnceLock`s). Do not admit the served person on any
  other route without a new record.
- **A new chat starts on the configured model without a proof, and nothing else does** (SD-12).
  Until it, a `serve` daemon with a private provider configured refused EVERY `/agent/start`
  (the 2026-09-10 QA's F1): the new-chat bind asked for a proof a keyless daemon cannot check.
  Four pieces, each load-bearing — measured by removing it: on a keyless daemon
  `new_chat_bind_decision` (`routes/agent.rs`) lets the configured default bind, while a keyed
  daemon still refuses a proof-less private first bind; `raise_baseline` makes a keyless
  daemon's `/agent/update_provider` measure every move onto a private model from Public, or the
  exemption would carry sideways to a private model nobody configured; the browser states the
  host's model as `X-Caller-Provider` (`userActionHeaders()` on `isBrowserSurface()`), without
  which a chat's first reply ratcheted it private and its next request 403'd; and
  `biorouter_server::launch` **pins the exemption to the configuration the daemon was launched
  with**. Tests:
  `cargo test -p biorouter-server --test new_chat_no_user_key` (its own binary: the digest is a
  process-global `OnceLock`).
  ⚠ **The exemption's first justification was FALSE and the fix is that pin.** It rested on
  *"`/agent/start` binds `BIOROUTER_PROVIDER`, a key only a proven person may write"*. The HTTP
  doors are shut, but `config.yaml` is not an HTTP resource: DR-14's filesystem deny is DEFERRED,
  the agent holds `developer__shell`, and `Config`'s cache is keyed on a `FileStamp` it re-`stat`s
  per read — so a model with a shell on a keyless daemon configured PUBLIC could write a private
  provider into the file and get a 200 with Private capability where `main` answers 409 (measured
  2026-09-12). The pinned set is `privacy::CAPABILITY_CONFIG_KEYS` verbatim, which since 2026-10-10 includes `BIOROUTER_MODEL`;
  pinning the provider NAME alone is not enough, because flipping `OLLAMA_HOST` to loopback moves
  `ollama`'s tier with the name untouched. ⚠ And `NoKeyInstalled` is **not** the same thing as
  "this is `serve`" — a desktop spawn satisfies it when `userActionKey` is undefined or the
  daemon's bounded 2s stdin read times out. That case is a repairable fault, so the desktop
  launcher declares its intent in `BIOROUTER_USER_ACTION_EXPECTED` and such a daemon keeps
  `main`'s refusal plus a startup `ERROR`. ⚠ Since 2026-10-10 `BIOROUTER_MODEL` is a capability
  key, because `ollama`'s `tier()` reads the model name (a cloud tag is Public through a loopback
  host); an unproven upsert or remove is refused like `OLLAMA_HOST`'s, and
  `the_model_key_is_a_capability_key_exactly_while_a_tier_reads_the_model` ties the classification
  to that read. Until then it was an integrity key in `NOT_CAPABILITY_CONFIG_KEYS`, pinned here by
  hand. ⚠ **Still unreachable in a browser, and out of SD-12's scope:**
  `/agent/cancel` and `/interrupt` require the proof unconditionally, so Stop and mid-turn
  steering cannot work on a keyless daemon. ⚠ `privacy_ar15_is_retired.rs`'s closure scan took
  the FIRST `TierRaiseNeedsUser` in `routes/agent.rs`, which from `eb594ded` was the new-chat gate
  and not AR-15's — it now starts at `update_agent_provider`, and follows the route's
  `BindStanding` into `bind_chat_provider`, where Gate A's body lives since the models tab's PR 3.
- **A control that can never work here says so, before it is touched** (SD-8). The same
  `Stdio::null()` that closes SD-1 means NO approval carrying `requires_user_proof` can ever
  be granted on a `serve` daemon — for anyone, always. So `confirm_tool_action` answers a
  refusal with `reason: "unproven"` or `"noKeyInstalled"` and a sentence written for a person;
  the approval card reads `isBrowserSurface()` up front and renders that in place of its
  buttons; and the roster withholds the tools whose only path runs through such an approval
  (skills' three mutations, the extension manager's install and delete). Browsing, searching
  and `manage_extensions` stay — the last one's approval is a fallback for an
  operator-pinned-off extension and its ordinary path needs none. ⚠ Not a security change:
  nothing that was refused becomes permitted. The availability flag is sampled ONCE per roster
  and threaded, so a roster can never half-believe a person is reachable.
- **Stop answers to the reach gate on a keyless daemon; steering does not** (SD-11).
  `/agent/cancel` and the two `/agent/continuation/*` routes take the proof on a daemon that
  holds a key, and on one that holds none gate through `authorize_agent_control` — the *same
  call* `/agent/stop` makes — via `reply.rs::authorize_turn_control`. Tightening that gate
  tightens who may press Stop in a browser. ⚠ **`/interrupt` is NOT one of them.** It keeps the
  proof on both kinds of daemon: the keyless arm's whole argument is that the caller already
  reaches the same effect through `/agent/stop` and `/reply`, and `/reply` is refused `409` by
  the BR-33 single-turn lock in the exact state where a steer lands — so admitting it would add
  silent mid-turn injection into a turn already in flight, which nothing else there can do
  (`reply.rs::steer_refusal`). Its keyless refusal carries `STEER_NO_KEY` and is **never an
  empty 403**, because an empty turn-control 403 is how `biorouter session attach` recognises a
  daemon that holds a key and asks the person for it. A subagent's tab stays refused throughout.
  ⚠ Keyless behaviour can only be tested in its own binary (the digest is a process-global
  `OnceLock`): `cargo test -p biorouter-server --test turn_control_no_user_key`.
  ⚠ **The CLI reads the refusal's shape, not its status.** `biorouter session cancel` / `attach`
  / `send` cannot ask a daemon whether it holds a key, so they send without the proof and ask the
  person for the key only on turn control's **empty** 403 — the keyed `Unproven` arm; every
  keyless refusal carries a sentence and is printed instead (`key_verdict` in
  `commands/session_watch.rs`). A sentence added to `Unproven`, or an empty keyless refusal,
  breaks the terminal silently — one never prompts on the desktop's daemon, the other prompts a
  `serve` user for a key that does not exist. Pinned from both sides.
- **Proof of a person is checked at the resolution choke point, not at one route.** Every door
  that answers a parked decision — the HTTP route, an application's WebSocket, ACP, the
  CLI prompt, the TUI modal, an ancestor agent's relay — passes a `DecisionAuthority` into
  `PendingUserActions::resolve_matching`, which refuses an *allow* on a proof-backed
  `ToolApproval` from a surface that cannot prove a person acted. It is a newtype with a
  private field, not an enum, because an enum variant is a literal any crate could write; a
  repo-walk test in `pending_user_action.rs` asserts the two privileged constructors appear
  only in `routes/action_required.rs` and the two CLI surfaces. ⚠ The gate keys on
  `is_allowed()` and the request's own flag, never on the variant — denials and cancellations
  land from anywhere, and a gate on `ToolApproval(_)` would kill every bridged coding-agent
  approval on the desktop. A refusing door must also immediately deny: a refusal leaves the
  caller parked by design, and nothing re-raises an ephemeral card.
- **The serving path.** `Settings.serve_ui` (`BIOROUTER_SERVE_UI`) →
  `routes::web_ui::attach`, called **after** `check_token` in `commands/agent.rs` so the shell
  and bundle sit *structurally outside* that middleware rather than being exempted by path.
  The document is gated by a browser token exchanged for an `HttpOnly; SameSite=Strict`
  cookie; the cookie authenticates **the document only** — API routes still take
  `X-Secret-Key`, so there is no CSRF surface and `check_token` needed no change. ⚠ The
  exchange does **not** consume the token — it is honoured as often as it is presented until the
  daemon stops, and the cookie's value *is* the token. Deliberate, not an oversight: SD-9 in
  `serve-decisions.md` records why single use was rejected. It used to be called "spent".
- **`routes::shell`** holds the 16 `/headless/*` paths — 17 handlers, since `/headless/settings`
  answers both GET and POST (path kept deliberately; the renderer builds
  `origin + '/headless'`). They had **no authentication at all** on the old
  binary and `fs_read` had no path validation; the port confines every filesystem handler to
  an allowlist and refuses credential stores by name.
- **WebSocket origins**: both socket gates (`/ui/workspace`, `/apps/{id}/agent`) ask
  `routes::UpgradeOrigin::is_this_daemons` — the `Origin` must match the request's own `Host`
  in **scheme, host and port** (`origin_matches_host`), which is what lets a browser reach the
  daemon at a LAN address nobody enumerated. The scheme is `http` unless a proxy in front says
  `X-Forwarded-Proto: https`, so a TLS proxy must forward both `Host` and that header. Beside it,
  the gates admit the origin of the address `biorouter serve --public-url` declares
  (`BIOROUTER_PUBLIC_URL`, `routes::PublicUrl`), which is how a proxy chain that rewrites `Host`
  or appends `http` to `X-Forwarded-Proto` (JupyterHub's configurable-http-proxy, issue #402)
  still reaches the live views. Chrome sends no Fetch Metadata on a WebSocket handshake (measured
  2026-10-16), so the browser cannot vouch for a socket the way it does for a page. The one
  other origin admitted is a renderer the launcher declares in `BIOROUTER_RENDERER_ORIGIN`:
  `main.ts` declares the dev renderer's vite origin (loopback `http`) or, packaged, the literal
  `file://`, and `just debug-server` declares vite's default. ⚠ **`file://` is admitted by NAME
  but only where it was DECLARED**, and only on the workspace gate — an Electron `file:` page is
  the one client that opens that socket, while an app's page is served by the daemon over http
  and so is same-origin with its own. It used to be admitted by name on *every* daemon, which
  meant a local `.html` opened in a browser cleared the origin gate on a `biorouter serve` host,
  where `/ui/workspace` is one of only two paths exempt from `check_token`; `serve` now strips
  the variable from the daemon it spawns. ⚠ Until QA-D F7 (2026-09-11) the gates also took
  `is_local_origin` — any
  loopback port, scheme ignored — so every local page's socket passed as the daemon's own.
  `is_local_origin` is the **CORS** rule now and nothing else; do not hand it back to a socket
  gate.
- **`serve` owns its daemon's lifetime**, because the daemon honours the token and serves the
  shell carrying its secret for as long as it runs: stopping `serve` is the only revocation.
  Two layers. Every exit path after the spawn goes through `stop_daemon` (SIGTERM, a 10 s grace,
  then SIGKILL and reap), with SIGINT/SIGTERM listeners installed *before* the spawn; and on
  Unix the daemon is started with `biorouterd agent --exit-with-parent <serve pid>`, which
  covers a SIGKILLed or crashed `serve`. ⚠ Until 2026-09 neither held — the `Child` was moved
  into a `spawn_blocking` wait, so only a terminal's process-group Ctrl-C ever reached the
  daemon and `kill <pid of serve>` orphaned it on the port. ⚠ The flag is opt-in and compares
  `getppid()` with the pid `serve` named, **not with 1**: an orphan is re-parented to the
  nearest subreaper (`systemd --user`, a container init), so `== 1` never fires there. Never
  pass it from the desktop.
- **The person on the page updates `serve`, and it comes back on the same address** (SD-19,
  owner 2026-11-14). `crates/biorouter/src/serve_update/` is shared by both processes: the daemon
  (`routes/serve_update.rs`, `GET /headless/update`, `POST …/check`, `POST …/install`) checks the
  release feed (GitHub, or `BIOROUTER_SERVE_UPDATE_FEED_URL`, https or loopback http), downloads the
  asset for its install kind and verifies the release's published SHA-256 `digest`; on the click
  it installs (a Linux package through its package manager as root or with `sudo -n`, a macOS
  bundle by a same-team signed swap; anything else is one line for a person), writes a restart
  plan and exits 75. `serve` (`commands/serve_restart.rs`) re-execs itself in place (same pid,
  argv, address and token; a minted token rides a 0600 resume record), then keeps the update when
  the new daemon answers or rolls it back and re-execs the old version. ⚠ The two POSTs need the
  person in the served page (`auth::served_person_present`, SD-18's proof), not only `X-Secret-Key`: an agent
  that recovers the secret with `ps eww` must not restart the server. ⚠ Only a daemon started with
  `BIOROUTER_SERVE_SUPERVISOR=restart-v1` (Unix `serve`) offers it; never set it elsewhere, since
  nothing would restart that daemon. ⚠ A package update refuses without the running version's own
  package to roll back to, and a package is never updated by replacing its files. The page learns
  the new daemon is up when its old secret answers 401, then reloads (`utils/serveUpdate.ts`).
- ⚠ **Three traps.** The app uses a **HashRouter**, so its routes live in the fragment and
  never reach the daemon — that is the only reason `/sessions/{id}` (a real API route) does
  not collide with the app's own; a history router would break pages silently. The bundle is
  **relative** (`npm run build:web` passes `--base ./` → `ui/desktop/src/web`), and that is safe
  only because `routes::web_ui` writes `<base href>` (`mount_href`: `./`, `../`, …) as the first
  element of the shell's head: without it a path that falls through to the shell asks for
  `/a/assets/...` and gets the shell back. It used to be **root-base** for exactly that reason,
  which made every reverse proxy path prefix 404 its assets (issue #402, SD-15 supersedes SD-4);
  do not go back, and do not drop the `<base>`. The renderer derives its API base from the same
  base URI, so nothing in the served page may assume it lives at `/`. And `<exe>/../web` resolves
  for the packaged app and Windows zip but **not** for deb/rpm (`/usr/bin/../web` = `/usr/web`),
  hence `/usr/share/biorouter/web`.
- **A proxied address counts as secure on the browser's word** (SD-15).
  `auth::reached_over_a_secure_context` admits a non-loopback `Host` when the request carries
  `Sec-Fetch-Mode` and `Sec-Fetch-Dest`, which a browser sends only to an https or loopback URL
  and script cannot forge. It no longer asks `X-Forwarded-Proto`: requiring it beside the metadata
  added nothing and refused JupyterHub, whose chain reports `https,http`. A plain-HTTP LAN
  address is still refused, because Chrome sends no Fetch Metadata there. ⚠ Chrome sends no Fetch
  Metadata on a WebSocket handshake ANYWHERE, so a handshake counts when its `Origin` is `https`
  (`is_a_websocket_upgrade_from_an_https_page`); without that arm every app's agent socket was
  refused behind an HTTPS proxy. Applications under a prefix: the page gets `<base href="./">`, the
  launch bounce goes to `./`, the app cookie carries no `Path`, and `sdk.ts` reads the prefix off
  its own address (`proxyPrefix`). Don't reintroduce a root-absolute `/apps/{id}/` in any of them.
- **Tests:** `cargo test -p biorouter-server --lib -- routes::web_ui routes::shell` (the `--`
  is required: cargo takes one filter before it and rejects a second with a usage error),
  `cargo test -p biorouter-cli --lib commands::serve`, the serve steps of `rust.yml`'s
  `integration (ubuntu, 3/3)` job, and `smoke_serve` in
  `scripts/smoke-test-release-artifacts.sh`. The lifecycle has its own binary,
  `cargo test -p biorouter-cli --test serve_lifecycle`, which runs the real `serve` and
  signals it by pid; ⚠ it needs a `biorouterd` from the same tree beside `biorouter`, which
  `cargo test -p biorouter-cli` does not build — run `cargo build -p biorouter-cli -p
  biorouter-server` first. CI runs it with the other integration binaries, in whichever
  `integration (ubuntu, N/3)` shard the weighted deal gives it to; a workspace-wide `cargo test`
  builds `biorouterd` for `biorouter-server`'s own integration tests.

### Crew (lab workspaces on a shared server)

Desktop Crew uses the conversation column through `CrewColumnSlot.tsx`.
Keep the workspace and status at the top, teams and agents in the scrolling
area and You at the bottom. Preserve privacy, host trust, pending approvals,
agent access and unread state across navigation and resize. A served browser
shows the desktop requirement without connecting.

User manual: [`docs/crew/`](docs/crew/README.md). Design contracts: `docs/crew/design/`, the October 2026
setup, open governance, deletion and full-access contract in
[`open-workspaces-and-automatic-setup.md`](docs/crew/design/open-workspaces-and-automatic-setup.md).

- **Where the code is.** One Linux binary, `biorouter-crew`, is both the host's broker and each member's
  bridge: `crates/biorouter-crew` (`broker.rs`, `broker/join.rs`, `remote.rs` for folder mode,
  `remote_full.rs` for full access, `probe.rs`). The daemon side is `crates/biorouter/src/crew/` (`mod.rs`
  the manager, `setup.rs` the setup service the GUI and CLI share, `context.rs`, `host_start.rs`), routes in
  `crates/biorouter-server/src/routes/crew*.rs`, agent tools in `agents/crew_extension.rs`, the CLI in
  `crates/biorouter-cli/src/commands/crew/`, the GUI in `ui/desktop/src/components/crew/`.
- **Every build carries the broker** (`crew-broker/linux-x86_64/` beside `biorouterd`, with a manifest), and
  setup sends it over SSH. Cross-build and stage it with
  `scripts/build-crew-broker-linux.sh ui/desktop/src/bin/crew-broker/linux-x86_64` (`just stage-crew-broker`,
  needs Docker); `BIOROUTER_CREW_BROKER_DIR` points a dev daemon at another copy.
- ⚠ **Folder mode needs Landlock ABI 3 (Linux 6.2+).** On an older kernel (Ubuntu 22.04's 5.15, such as
  `leo.ucsf.edu`) every folder command is refused, and only full access ("As me on the server") runs commands.
- **The live two-account harness is not in the repo.** It lives in `~/biorouter-runs/crewleo/` (findings,
  evidence and scripts against real accounts): read it for context, never commit it.
- `node scripts/check-crew-manual.mjs` holds the manual to the code (mutant suite:
  `node --test scripts/check-crew-manual.test.mjs`). A new `crew_*` code, quoted string or data path needs
  its line in `docs/crew/`.

### Local dictation

whisper.cpp, vendored at `vendor/whisper.cpp/source/` (pin `4da27c41cebadb3cbbcd2563e9c7cbc8d84bdcad`),
is compiled into every default `biorouter` and `biorouterd` by `crates/biorouter-dictation/build.rs`.
Design and the record of what was built: [`docs/dictation/`](docs/dictation/README.md). The manual
pass per surface and the dated measurement log:
[`docs/releases/dictation-test-checklist.md`](docs/releases/dictation-test-checklist.md). No speech
model ships in any artifact; a person installs one, checked against a SHA-256 pin compiled into the
binary, from `BaranziniLab/biorouter-models`.

- **The engine runs in a worker, never inside the daemon or an interactive CLI.** The running binary
  starts itself again with the hidden first argument `__br-dictation-worker` (`WORKER_MARKER` in
  `crates/biorouter-dictation/src/worker/mod.rs`) and a role: `engine`, `self-test`, or `capture`,
  the terminal's microphone child, which only `biorouter` links (through
  `crates/biorouter-dictation-capture`), so `biorouterd __br-dictation-worker capture` exits 2 (P-10).
  `run_if_invoked()` sits in both `main()`s right after `complete_libnotify_init()` and before the
  runtime, logging and configuration, so a worker never writes a log file, never reads `config.yaml`
  and never moves the Windows legacy folder. The marker is not a clap subcommand and never shows in
  `--help`. Exit codes: 2 a role this binary lacks, 20 an unsupported processor, 21 an unpinned file
  handed to the self test, 22 a failed self test check, 65 a frame it cannot parse, 70 a panic.
- **Build traps.** Rules that look optional and are not; most were found by a failure in the build
  spike.
  - `build.rs` panics on an Apple target when `MACOSX_DEPLOYMENT_TARGET` is unset. Unset, `cc`
    compiled at the SDK version and the binary strongly imported a macOS 15 class, so dyld would
    refuse the whole `biorouterd` on macOS 12 to 14, which no worker can isolate because it is the
    same binary. The minimum OS guard is `.cargo/config.toml` (12.0) plus
    `scripts/check-macos-deployment.sh` in `release.sh` and the macOS leg of `rust.yml`.
  - CMake builds `Release` whatever the Cargo profile (`cmake::Config::profile("Release")`): the
    `cmake` crate maps opt level 0 to Debug and `z` to MinSizeRel, so `just run-dev` and the
    Dockerfile's `CARGO_PROFILE_RELEASE_OPT_LEVEL=z` would otherwise get an unoptimised engine.
    `GGML_NATIVE=OFF` always, OpenMP off, static libstdc++ on Linux and mingw, no bindgen (the shim
    is built with `cc`), and the vendored tree must be unchanged after the build (a metadata
    snapshot in `build.rs`; `scripts/check-vendored-whisper-cpp.sh` checks the content hashes), so
    a build step that writes into it fails. `scripts/check-dictation-build-prereqs.sh` (in `guards`) checks that the Docker
    builder and hermit carry `cmake`, that the `Release` profile is set, and that `bindgen` arrives
    only through `aws-lc-sys`.
  - No pull request job links the Linux or Windows binaries: `cross-check` checks the code
    (`cargo check` for Linux on `main`, one Clippy pass for Windows), which compiles the C and C++
    in the cross image but never links. A change to the engine, its
    build or `vendor/whisper.cpp/` dispatches `rust.yml` before merge, which also runs
    `cross-build-nightly` and `windows-native-dictation`, and links the green run.
  - **The MSVC `test` leg builds the engine, not the `no_engine` stub (M-3).** The constant
    `MSVC_NATIVE = true` in that `build.rs` decides it; `false` would make every `*-windows-msvc`
    build answer `no_engine`. The `windows-latest` leg of `rust.yml`'s `test` job runs the engine's
    lib tests in "cargo test (workspace, lib + bins)" and the real `biorouterd` self test in "cargo
    test (dictation engine and worker roles)". Shipped Windows binaries are mingw, which
    `cross-build-nightly` and `windows-native-dictation` cover. PR-09 chose this before any
    dispatched run had built it (2026-11-05), as the plan prefers; flip the constant only when a
    dispatched run shows the MSVC build cannot be fixed, and record that here with the run id.
- **The `?no-inline` trap.** Vite inlines assets under 4,096 B as `data:` URLs, the PCM worklet
  included, and the renderer's CSP blocks a `data:` or `blob:` worklet, so dictation dies on the
  first click everywhere with `AbortError: Unable to load a worklet's module`. The import is
  `./pcmCapture.worklet.js?url&no-inline`, and `vite.renderer.config.mts` also sets
  `build.assetsInlineLimit` to a function that refuses `*.worklet.js`. Keep both: `frontend.yml`'s
  `dictation-capture-electron` job builds with Vite's default limit as well and turns red when
  `no-inline` is taken off the import.
- **The fake permission switch trap.** Never pass `--use-fake-ui-for-media-stream` anywhere under
  `ui/desktop/`; a source guard refuses it. With it, Electron skips the permission handler entirely
  (zero handler calls, audio and video granted under a deny-all policy), so every permission test
  passes while testing nothing. Fake audio is `BIOROUTER_TEST_FAKE_MIC_WAV` in an unpackaged app,
  which adds `--use-fake-device-for-media-stream --use-file-for-fake-audio-capture=<wav>%noloop`,
  plus `--disable-features=AudioServiceSandbox` on macOS, where the sandboxed audio service
  otherwise cannot read the WAV and the track is silence (RMS 0). Fake audio is not a physical
  microphone, and the checklist records the two apart.
- **The fn key and the indicator (macOS).** Hold fn to talk, double-tap fn for hands-free
  (`ui/desktop/src/utils/fnGesture.ts`; routing in `utils/dictationFnKey.ts`, the composer side in
  `components/dictation/fnGestureClient.ts`). Electron cannot see fn, so `crates/biorouter-fnkey`,
  a listen-only Quartz event tap with no dependencies, runs as the app's child while the shortcut
  is on and speaks protocol v4: fn down (with `mod`, the one of Shift, Control or Option held with
  it, or none), fn up, `chord` (one of those three joined a bare press within 100 ms), `held` (the
  press is still down 300 ms later) and "another key" (while fn is down, or a real hardware key or
  Command soon after a release; Shift, Control and Option after a release no longer count), each
  with the event's own time; it judges key codes, autorepeat and the event source inside itself
  and writes none of them. Version 4 also reports when the listener drops or resets a gesture. The app requires protocol v4. A modifier plus
  fn does what fn does (owner ruling O-46): **Dictation key** is Automatic (fn, plus the modifier
  plus fn at any time, and fn alone left to a listed app while it runs), fn, or the modifier plus
  fn; **Key held with fn** is Option (`DEFAULT_FN_MODIFIER`, O-49: Wispr Flow binds Control+fn
  to its own lens action, so Control is no longer the default), Control or Shift, never Command. A
  collision is an app on Biorouter's reviewed list (`utils/fnCollision.ts`, Wispr Flow only) among
  the bundle ids the helper's `listeners` line reports from `CGGetEventTapList`, which asks for no
  permission and creates nothing; only that table's names reach the interface, because Siri and
  hotkey tools tap modifier keys on most Macs. When a listed app appears after the helper started,
  main restarts the helper once while idle (the ordinary start path, so Biorouter's tap stays
  ahead of a filtering one): never a second tap, never a prompt. No button sets **Press 🌐 key to**
  (O-47). ⚠ It creates the tap only after `CGPreflightListenEventAccess` says Input Monitoring is
  granted, because creating one without it makes macOS prompt; the prompt comes only from **Open
  Input Monitoring** in Settings. Never add a code path, test or script that creates a tap or
  calls `CGRequestListenEventAccess` unasked. The setting is `<config>/dictation/fn-key.json`,
  written only by main, like `anywhere.json`. `ui/desktop/scripts/build-fn-key-helper.mjs` stages
  it for `bundle:default` and `bundle:intel`, and `release.sh verify` checks it is in the app, for
  the app's architecture, at macOS 12.0 (`scripts/check-fn-key-helper-bundled.sh`). Typing into
  the app in front (DD-97) is a second, post-only helper, `crates/biorouter-textinsert`, staged
  and checked the same way (`scripts/check-text-insert-helper-bundled.sh`, which also requires the
  daemon's Team ID), with its setting in `<config>/dictation/insert.json`; its `inserted` answer
  says how it left the clipboard (`restored`). It clears originals marked concealed and skips
  the paste while macOS Secure Event Input is on. The v3 insert request carries the sender’s
  absolute deadline. Main waits for a timed-out insert’s original helper to finish recovery
  before review. **Copy last dictation** and its review card share one five-minute deadline. ⚠ Same
  rule for its Accessibility grant: only the Settings button's
  `dictation:insert:open-settings` may call `requestAccess` (the one path to
  `CGRequestPostEventAccess`), and its tests use a named pasteboard, never the general one. The
  on-screen capsule (`utils/dictationIndicator.ts`) is a non-focusable, click-through panel fed
  only an activity word and a level over `dictation:indicator`; main paints it from the generated
  theme tokens for the family and mode a window reports as words over `theme:appearance`, never a
  colour from a page (DD-99). ⌘⇧D keeps working; on macOS AppKit hides D's key up while ⌘ is held,
  so its hold is timed to the first modifier release ([surfaces](docs/dictation/surfaces.md),
  "Gestures").
- **The dictionary tier rule.** `bias_set` in `crates/biorouter/src/dictation/bias.rs` is the only
  producer of the entries recognition may use, and one value feeds the token prompt, the decoder
  bonus and every correction step (DD-36); `eligible_entries_are_built_only_by_bias_set` pins its
  constructor to that file. A private row shapes dictation only for a private target AND a caller
  with private standing (the user action proof, a stated private `X-Caller-Provider`, or a person at
  an interactive terminal), because Whisper copies its prompt into the transcript on silence. A
  private row also carries the institutions of the chat it was written in, those behind the chat's
  model and those whose connectors it touched (`sessions.session_affiliations`, O-35), and each one
  is asked through `affiliation::gate_cross_affiliation_warning`, never by a hand comparison (P-16).
  An unreadable record stores `{"institutions": []}`, which only a local model clears; a target
  whose model is unstated (no live agent yet) gets only the private rows with no institution, which
  the owner kept on 2026-11-10 (O-43). Crew, the clipboard and the app preview use public terms
  unless the person includes private terms for one recording; ACP is public only. The `dictionary`
  capability is on in a fresh configuration (owner, 2026-11-19, replacing DD-51's off) and a
  `config.yaml` that saved it off keeps it off; `install --yes` with no suggest flag keeps the
  configuration's value. The workspace doors refuse it by name, and the delegation gate never
  counts it. The chat
  extractor is on in a new store (`LEARN_FROM_CHATS_DEFAULT = true` in
  `crates/biorouter-dictation/src/store/schema.rs`, owner 2026-11-19, replacing O-44's off); a
  store that saved its setting keeps it, and a store with no file yet reads as a new one, so
  `extractor::admission_stamp` admits it at version 0 and the first observation creates the file.
  ⚠ Zero is a real version there (no file); the watcher's "not admitted" is `u64::MAX`, never 0,
  or the switch would read on while nothing is learned. With both on, a Private chat still teaches
  the extractor nothing, and a public model's `list_terms` sees public suggestions from the
  person's other public chats but never a private row. Its switch, the
  `agent_writes` select, the capability switch and **Find words** are Settings rows
  (`settings/models/DictionarySettingsRows.tsx`); the Dictionary page holds the words alone. A row
  left out changes no field of a response. All of it is accident prevention for cooperative
  actors: a shell can still read `dictionary.json`.
- **Where the tests run.** Every dictation integration binary runs in `rust.yml`'s offline step,
  with no line in its exclusion table; a test that needs a real model or the network is `#[ignore]`
  in the same binary (`dictation_accuracy`, `model_download_live`, `dictation_extractor_precision`),
  run by `dictation-accuracy.yml` or by hand. Keyless cases live in their own `*_no_user_key.rs`
  binaries, because the user action digest is a process-global `OnceLock`. Engine tests in CI use
  the CPU only; Metal is proved by `smoke_mac` and the checklist. The `serve` job drives Playwright
  Chromium and Firefox with fake audio, the nginx prefix and the 413 halving;
  `dictation-capture-electron` loads the worklet from `app.asar`; `cross-build-nightly` runs
  `check-dictation-isa.sh` under `qemu-x86_64 -cpu Nehalem` and the glibc floor;
  `windows-native-dictation` runs the shipped mingw binaries natively under a folder name with a
  character outside ASCII (M-1). ⚠ The Jupyter AI persona's Python tests
  (`integrations/jupyter-ai/tests/test_persona.py`, which pin the `BIOROUTER_ACP_CLIENT=jupyter-ai`
  that keeps `/dictate` out of Jupyter AI) run in `frontend.yml`'s `Jupyter AI package` job, which
  the required `Unit tests (vitest)` gate needs. They start a stand-in for Biorouter, so checklist
  row S12.7 is still the only check of the list a person sees in JupyterLab. No accuracy figure
  about dictation goes into user documentation, release notes, the announcement or the interface
  (DD-95).

### Communication Flow

```
CLI (offline)  → calls biorouter crate APIs / the on-disk session store directly
CLI (live)     → HTTP + SSE to a running biorouterd
GUI            → Electron main spawns biorouterd → React renderer communicates
                 via HTTP/WebSocket (type-safe client from generated OpenAPI)
```

The CLI is **two** things, and the split is the commonest CLI failure:

- `session list` / `export` / rename / remove touch only the on-disk session store
  and need nothing running.
- `session send` / `watch` / `attach` / `cancel` require a **reachable
  `biorouterd`**, because live turns are process state, not files.

The trap: the desktop app starts its daemon on an *ephemeral* port under a
per-launch random secret (`ui/desktop/src/biorouterd.ts`, `main.ts`), and writes
neither of them anywhere the CLI can read. **Having the app open does not satisfy
the requirement.** Starting your own `biorouterd agent` gives you a *second* daemon
that shares the session store (a directory) but not live turns (process memory),
so `session watch` will report nothing running while the GUI is visibly working.
To make both halves share one process, use the external-backend setup in
[`docs/agent-loop/workspace-control.md`](docs/agent-loop/workspace-control.md).

After changing server routes, always run `just generate-openapi` to regenerate the TypeScript client.

## Configuration

- User config: `~/.config/biorouter/config.yaml` (providers, API keys, extensions)
- Session history: `~/.config/biorouter/sessions/` (SQLite)
- Workflows/skills: `~/.config/biorouter/workflows/` and `~/.config/biorouter/skills/`
- Windows: everything above sits under `%APPDATA%\UCSF\biorouter` (`config\`, and `data\`, which also holds state and logs because etcetera's Windows strategy has no state dir), the cache under `%LOCALAPPDATA%\UCSF\biorouter`, and the non-roaming local data folder (speech models for dictation, `Paths::in_local_data_dir`) under `%LOCALAPPDATA%\UCSF\biorouter\data`; elsewhere the local data folder is the data folder, and under `BIOROUTER_PATH_ROOT` it is `<root>/data`. The author segment is `APP_AUTHOR = "UCSF"` in `crates/biorouter-mcp/src/app_folder/mod.rs`, deliberately not the product name, because Electron's own user-data folder on Windows is `%APPDATA%\Biorouter` and the two must stay apart; macOS and Linux use XDG, which never reads the author. Earlier releases used another author folder, **the legacy folder**, whose name is spelled only by `LEGACY_APP_AUTHOR` (once in Rust, once in `ui/desktop/src/utils/appFolder.ts`; never write it anywhere else, see the retired-name guard).
  - **Resolution, on every call, in every process:** the legacy folder while it is present (a check that fails counts as present) and the current one is known absent; otherwise the current one, which wins when both exist (the legacy one is then left alone and the desktop app says so at start).
  - ⚠ **Only the daemon moves it.** `biorouterd agent` calls `app_folder::move_for_this_process()` before logging (`biorouter-server/src/main.rs`); the CLI, `biorouterd mcp` children and the desktop main process never move anything. It moves only when the legacy folder is present, the current one absent (both known) and no other Biorouter process holds the legacy folder's `.biorouter-folder.lock` (`MOVE_LOCK`): every process that resolves the legacy folder holds that lock shared for life (through `platform_dirs`), because `Config::global`, the session store and the log directory freeze the path. The move drops `.folder-move-pending` (`MOVE_MARKER`) into the legacy folder first, then makes one rename inside one base, so it is atomic and never a copy.
  - **The rewrite** (`app_folder/rewrite.rs`) then fixes stored absolute paths that pointed into the legacy folder, the ones that break silently otherwise: the per-chat `uv run --directory` snapshots of `.brxt` extensions, the knowledge base list, Crew's `daemon-profile.json` and a marketplace extension's provenance `install_dir`. It edits each file's text, matching both the environment's and `fs::canonicalize`'s spelling of the base, and writes only when re-parsing the new text equals rewriting the old parse; transcripts, logs, `*.bak*` and venvs are left alone. The marker travels with the tree, so a crash between the rename and the rewrite is finished on the next start.
  - ⚠ **The desktop resolves by the same rule in `appFolder.ts`, and the two must agree.** Both run one table of cases, `app_folder/resolution-cases.json`, and `the_desktop_constants_match_these` (`app_folder/tests.rs`) reads `appFolder.ts` and pins `APP_AUTHOR`, `APP_NAME` and `LEGACY_APP_AUTHOR` equal across the two languages. User-facing steps: [`docs/troubleshooting/common-problems-and-fixes.md`](docs/troubleshooting/common-problems-and-fixes.md).
- Shared daemon user-action key (macOS and Linux): `~/.local/state/biorouter/daemon/user-action-key.json`, mode 0600, written by whoever starts the daemon (desktop app or `biorouter crew`), read by every later client, removed by the daemon on exit. Nobody types an approval secret; a daemon whose key is missing or refused is stopped and replaced.
- Secrets: OS credential store (macOS Keychain / Windows Credential Manager / Linux Secret Service) via the `keyring` crate, read once per process and cached in memory so macOS shows at most one Keychain authorization prompt per run (tell users to click "Always Allow"). `BIOROUTER_DISABLE_KEYRING=true` switches to plaintext `secrets.yaml`; headless Linux falls back to it automatically. On Windows the secrets blob is chunked across credentials (2560-byte cap each). `just copy-binary` re-signs dev binaries with the Developer ID (when present) so Keychain grants survive rebuilds. Logic in `crates/biorouter/src/config/base.rs`; see `docs/security/secret-storage.md`.

Key environment variables:
- `ALPHA=true` — Enable alpha features
- `BIOROUTER_EXTERNAL_BACKEND=true` — Use external backend (for UI dev)
- `BIOROUTER_EXTERNAL_PORT` — Backend port (default 3000)
- `BIOROUTER_SERVER__SECRET_KEY` — Server auth key (default `test` in debug-server mode); uses `__` for nested config keys
- `BIOROUTER_RECORD_MCP=1` — Re-record MCP integration test cassettes (VCR-style)
- `BIOROUTER_UPDATE_FEED_URL` — Override the auto-update feed (GitHub by default) with a generic static-file feed (`latest-mac.yml` + per-arch app zips). For self-hosted/enterprise update mirrors and for the one-click-update swap test (`ui/desktop/scripts/notarized-swap-test.sh`). See `docs/releases/auto-update-test-checklist.md`.
- `BIOROUTER_SERVE_UPDATE_FEED_URL` — Replace GitHub's release API as the feed a `biorouter serve` daemon updates from (SD-19): a mirror, or a live test's local feed. `https`, or `http` on loopback only.
- `BIOROUTER_UPDATE_AUTO_INSTALL=1` — Test-only: auto-trigger `quitAndInstall` on download (gated behind `BIOROUTER_UPDATE_FEED_URL`, so it never fires in production).
- `BIOROUTER_SKIP_NOTARIZE=1` — Build a signed-but-not-notarized macOS app (forge.config.ts), for fast local/test builds. Release builds leave it unset (fully notarized + stapled).

**macOS packaging gotchas (learned building the one-click-update test):** package under **hermit Node 24** (`source bin/activate-hermit`), not Homebrew Node 26 — under Node 26 `electron-forge package` silently no-ops (exits 0 with no `.app`). And ensure `ui/desktop/src/bin/{biorouter,biorouterd}` are the macOS **arm64** Mach-O binaries (`just copy-binary` or restage from `target/release/`), not the Linux ELF binaries a prior Linux release leaves behind — otherwise the bundled backend can't exec and the app quits on launch. Build only `--targets @electron-forge/maker-zip` to skip the DMG maker's `appdmg` native dep when you just need the auto-update zip.

## Documentation

**All prose documentation goes under `docs/`. There is no other documentation folder — do not create one.** No `proposals/`, `plans/`, `notes/`, `rfcs/`, or a stray Markdown file at the repo root. A `proposals/` folder was created in July 2026, drifted into holding a stale duplicate of a document already migrated into `docs/`, and was deleted on 2026-07-26; that is the failure mode this rule exists to prevent. The only Markdown outside `docs/` is a **closed** list of root files plus per-package READMEs that ship next to the code they install (for example `integrations/jupyter-ai/README.md`, `landing/`). The root list, in full:

- **What GitHub and the project's governance expect:** `README.md`, `CONTRIBUTING.md`, `SECURITY.md`, `BUILDING.md` / `BUILDING_DOCKER.md` / `BUILDING_LINUX.md`, `GOVERNANCE.md`, `MAINTAINERS.md`, `ACCEPTABLE_USAGE.md`, `RELEASE.md`.
- **AI-contributor steering files:** `CLAUDE.md` (this file), `AGENTS.md`, `HOWTOAI.md`. These must sit at the repo root because the tools that read them look there — moving one under `docs/` would silently stop it being loaded.
- **`design.md`** — the Parchment design system, cited by the theme-families section above.

The list being closed is the point: adding a root Markdown file means amending this list, not appending quietly.

Agent skills under `.claude/skills/` are tool configuration, like `.claude/workflows/` and `.claude/commands/`, not a documentation folder: their Markdown sits where Claude Code loads it, and anything a person should read still goes under `docs/`.

Two docs govern the tree and both are binding:

- [`docs/organization.md`](docs/organization.md) — **where** a document goes. Living documentation is filed by subsystem at the top level; records of finished work go to `docs/history/<campaign>/`. A new subsystem folder needs a `README.md` index, a row in `docs/README.md`'s by-topic table, and a row in `docs/organization.md` §2.
- [`docs/contributing/documentation-style.md`](docs/contributing/documentation-style.md) — **what it looks like inside**. Every file opens with the context header (`> **What this is.** / **Status:** / **Audience:**`), uses sentence-case headings, kebab-case filenames, and closes with `## Related documentation`.

A proposal or design is not an exception: write it in the subsystem folder it belongs to with `Status: Proposed`/`Current`, and move it to `docs/history/` when the work concludes.

## Repository skills for agents

Four skills in `.claude/skills/` hold the owner's rules for long agent campaigns. Claude Code loads each `SKILL.md` description on its own; read the whole skill when its case comes up.

- `resource-watchdogs`: before a campaign that builds or tests in parallel, before deleting anything to free disk, and when builds, tests or agents fail or stall in a way that could be the machine.
- `pr-ci-merge`: before you commit or push, when you open or watch a pull request, decide whether one may merge, sync a branch with `main`, or depend on what lands for a release.
- `campaign-orchestration`: when the main session runs workflows and subagents (fan-out lanes, fix-and-review loops, a usage-cap pause, a handoff to the next agent).
- `external-skill-triage`: when outside skills, plugins, MCP servers or agent harnesses are triaged into the BAAM marketplace, from scouting through release and listing.

The folder is ignored with the rest of `.claude`, so a new file in it needs `git add -f`.

## Code Review Standards

From `.github/copilot-instructions.md`: Reviews focus on **security, correctness, and architecture patterns** — not style (handled by CI) or refactoring suggestions. Flag issues only with >80% confidence. Security-sensitive code (auth, permissions, credential handling) requires human review regardless of AI assistance.

From `HOWTOAI.md`: Avoid using AI-generated code for security logic, complex business rules, or schema migrations without thorough human review. Always get human review for MCP protocol implementations and async/concurrency logic.

Use `.biorouterhints` to guide BioRouter's coding style (patterns, error handling, tests) and `.biorouterignore` to protect sensitive files from being read by the agent.

## Connected Repositories & Ecosystem

BioRouter is the hub of a small ecosystem of Baranzini Lab / UCSF repositories: the app itself, its public website + marketplace, a shareable-skills repo, and a set of installable MCP "agent" extensions and skill packs. This section maps every related repo/resource so a future session knows how the pieces fit together. All GitHub URLs below were verified to return HTTP 200 on 2026-06-20 unless noted.

### Core repos

| Repo | Purpose | Local path | GitHub |
|------|---------|------------|--------|
| **biorouter** (this repo) | The main app: Rust workspace (CLI `biorouter`, daemon `biorouterd`, core agent lib, MCP servers) + Electron/React desktop GUI. | `/Users/wgu/Desktop/biorouter` | https://github.com/BaranziniLab/biorouter |
| **landing site** (now in this repo) | Public website + docs, deployed at **http://biorouter.ucsf.edu/** (custom-domain GitHub Pages, `CNAME` = `biorouter.ucsf.edu`). Hosts the BAAM marketplace (`baam.html`), `download.html`, `docs.html`, `skills.html`, and the machine-readable **`registry.json`** (the authoritative marketplace catalog of extensions + skills). **As of the 2026-06-29 consolidation it lives in this repo under [`landing/`](landing/)** and is published by [`.github/workflows/deploy-landing.yml`](.github/workflows/deploy-landing.yml) (Pages source = "GitHub Actions") — so the site ships and versions with the app. The `biorouter.ucsf.edu` custom domain was **cut over** to this repo (released from `biorouter-landing`, claimed on `biorouter`); the live site now serves from `landing/`. The standalone `biorouter-landing` repo was **deleted** (remote + local) on 2026-06-29 after verification; its full history was archived to a git bundle (`~/Desktop/biorouter-landing-archive-2026-06-29.bundle`) kept as insurance. This `landing/` folder is now the single source of truth for the site. See [`landing/MIGRATION.md`](landing/MIGRATION.md). | `/Users/wgu/Desktop/biorouter/landing` | https://github.com/BaranziniLab/biorouter (was: https://github.com/BaranziniLab/biorouter-landing) |
| **biorouter-skills** | Shareable Biorouter skills. Each skill ships as a GitHub Release asset `skill-<id>` → `<id>.zip`. Local clone has two remotes: `baranzini` → BaranziniLab (canonical) and `origin` → Broccolito (dev fork). | `/Users/wgu/Desktop/biorouter-skills` | https://github.com/BaranziniLab/biorouter-skills (fork: https://github.com/Broccolito/biorouter-skills) |
| **biorouter-usage-dashboard** | Internal usage tracking: a live dashboard of release downloads, served at https://baranzinilab.github.io/biorouter-usage-dashboard/. Not advertised (see below). | `/Users/wgu/Desktop/biorouter-usage-dashboard` | https://github.com/BaranziniLab/biorouter-usage-dashboard |

### Usage dashboard (download tracking)

This is how Biorouter usage is tracked. GitHub releases are the only distribution
channel, and GitHub keeps only a running download total per release file with no
history, so a separate repository collects those totals every day and publishes a
dashboard. Before answering a question about downloads, users or adoption, read the
dashboard rather than summing `gh release` counts by hand.

- **Where:** repo [BaranziniLab/biorouter-usage-dashboard](https://github.com/BaranziniLab/biorouter-usage-dashboard)
  (public), local clone `/Users/wgu/Desktop/biorouter-usage-dashboard`, site
  https://baranzinilab.github.io/biorouter-usage-dashboard/. Its machine-readable data is
  `data/dashboard.json` on the site.
- **⚠ Not advertised, by owner ruling (2026-11-06).** Never link the dashboard from the
  Biorouter website (`landing/`, biorouter.ucsf.edu), the README, release notes, the docs or
  the app. It carries `noindex` so search engines skip it. The repository traffic panels on
  it (views, referrers, popular pages) are public there on purpose; do not remove them.
- **How it updates:** the `daily.yml` workflow runs `scripts/collect.mjs` at 01:23 UTC,
  commits the history under `data/` (`events.jsonl` holds every rise in a count) and deploys
  GitHub Pages. Between runs the page reads this repo's releases from the GitHub API in the
  browser every 5 minutes and adds what changed.
- **Measured since 2026-11-06 19:13 UTC.** Earlier days are estimates: the totals that
  existed then are spread evenly across the days each release was the newest one. Do not quote
  an earlier daily figure as measured.
- **What counts as what** (the classifier is `public/classify.js` there):
  - **New installs:** `.dmg`, Windows `Setup.exe` and zip, Linux `.deb`/`.rpm`. Windows
    updates download the installer, so they land here too.
  - **Auto-updates:** `Biorouter-darwin-*.zip`.
  - **CLI packages:** `biorouter-cli` `.deb`/`.rpm`, plus older headless and CLI binaries.
  - **Update checks:** `latest-mac.yml`, read by every running Mac app at launch and every
    3 hours. They are about 80% of all GitHub download counts and are **not downloads**;
    adding them in inflates usage roughly fivefold.
- ⚠ **The release asset names are a contract with that classifier.** Renaming or adding a
  release artifact (the 11 assets in "Release assets" above, `forge.config.ts` makers,
  `scripts/release.sh`) without updating `public/classify.js` files the new asset under
  "Other" and silently drops it from every platform and kind total. Update both together.
- **Traffic needs a secret.** The workflow token cannot read this repo's traffic API or list
  its stargazers. Traffic history grows only once a fine-grained token with
  **Administration: Read** on BaranziniLab/biorouter is saved as `TRAFFIC_TOKEN` in the
  dashboard repo. Stars fall back to the stored list plus the repository's star count.
- **Ecosystem coverage comes from the registry.** Skills, extensions and workflows are read
  from the repositories named in https://biorouter.ucsf.edu/registry.json, so a new BAAM
  listing is counted from the next daily run with no dashboard change.

### Marketplace & docs (BAAM)

**BAAM** = the Biorouter Agent/extension/skill marketplace, served from the landing site. The durable, machine-readable source of truth is `registry.json` in the landing repo (`"source": "https://biorouter.ucsf.edu/baam"`), which the app reads to list and one-click-install extensions (`.brxt` bundles) and skills (`.zip`).

- Marketplace page: http://biorouter.ucsf.edu/baam.html
- Registry (catalog JSON): https://biorouter.ucsf.edu/registry.json (source: `landing/registry.json` in this repo, generated by `landing/scripts/build-registry.mjs`)
- Docs: http://biorouter.ucsf.edu/docs.html · Skills gallery: http://biorouter.ucsf.edu/skills.html · Downloads: http://biorouter.ucsf.edu/download.html
- Baranzini Lab: https://baranzinilab.ucsf.edu/ · UCSF: https://www.ucsf.edu

### Extension agents (installable MCP servers, `.brxt` bundles)

These are pluggable MCP extensions distributed via the marketplace; each lives in its own repo and publishes a `.brxt` bundle as a GitHub Release asset.

| Extension | Purpose | GitHub | Notes |
|-------|---------|--------|-------|
| **SPOKE Knowledge Graph** (`spoke`) | Cypher queries on the SPOKE biomedical knowledge graph (diseases, genes, proteins, drugs, pathways); bundles the `spoke-knowledge-graph` and `spokeagent-query-jobs` skills. | https://github.com/BaranziniLab/biorouter-spoke | Since 0.5.5 needs a SPOKE gateway login from the Baranzini Lab (`KNOWLEDGE_GRAPH_USERNAME`, `KNOWLEDGE_GRAPH_PASSWORD`, both required, temporarily) and the UCSF network or VPN; there is no shared-account fallback. No passcode since 0.5.3. |
| **UCSF OMOP** (`ucsfomop`) | Natural-language SQL over the UCSF OMOP de-identified clinical database (OMOP CDM EHR data, read-only). | https://github.com/BaranziniLab/biorouter-ucsf-omop | Requires UCSF credentials. |
| **UCSF Clinical Data Warehouse** (`cdw`) | Multimodal natural-language access to the UCSF Clinical Data Warehouse (cohorts, labs, imaging, notes/NLP); read-only. | https://github.com/BaranziniLab/biorouter-ucsf-cdw | Requires UCSF network credentials (`CAMPUS\username`). |
| **Playwright for Biorouter** (`biorouter-playwright`) | Browser automation via Microsoft's `@playwright/mcp` (navigate, extract, fill forms); no vision model needed, needs Node.js. | https://github.com/BaranziniLab/biorouter-playwright | |
| **CodeGraph for Biorouter** (`biorouter-codegraph`) | Code knowledge graph of one project (explore, symbol lookup, search, callers) on upstream CodeGraph 1.6.4, about 30 languages; never indexes `$HOME`. | https://github.com/Broccolito/biorouter-codegraph | Broccolito org. |
| **BiorOffice** | Create/read/edit Word/Excel/PowerPoint from chat (built on OfficeCLI 1.0.163, no MS Office needed); ships four bundled office skills. | https://github.com/BaranziniLab/biorouter-office | Moved from the Broccolito org in 1.1.0; the old URL redirects. |
| **gptr** | Works inside an R session the person already has open, through the gptr package (inspect, analyse, plot, fix objects in memory). | https://github.com/Broccolito/gptr | Local extension id **`gptr`** (tools `gptr__sessions`, `gptr__inspect`, `gptr__r`), renamed from `gptragent` on 2026-11-28. `gptragent` is still recognised: BAAM now lists `gptr` (its old `gptragent` listing was removed on the owner's decision of 2026-12-06, while the compiled rename and both retraction lists stay, so existing installs keep working) and installs `gptr.brxt` from gptr's own `v1.5.0` release (GitHub Latest), whose name and entry point are `gptr`; an existing directory and launch command remain usable, and current clients project a sole configuration to `gptr`. An install of the bridge at 1.4.0 or older starts `gptragent`, so the updater refuses the new bundle (it changes the entry point) and the install needs a reinstall; an install of the earlier `bridge-v1.5.0` prerelease already reports 1.5.0, so the updater leaves it on those bytes until a reinstall. **Public** under both ids (owner decision 63, 2026-12-05): any model can use it, and a chat that holds private data uses it on a private model. A chat that already used it stays private (the ratchet is permanent). It left the closed private set in `build-registry.mjs`, and because the learned private sets only grow, the daemon and the renderer each carry a compiled retraction list (`RETRACTED_PRIVATE_EXTENSIONS` in `privacy/registry_live.rs`, `RETRACTED_PRIVATE_EXTENSION_KEYS` in `baam/privateSet.ts`, pinned together by a test). It is public from the Biorouter release after 1.94.9; 1.94.9 and earlier still treat it as private and give its tools only to private models. The bridge lives in the gptr repository (through 0.1.2 it was Broccolito/GptrAgent, now archived) and ships with gptr's releases under gptr's version (1.5.0, asset `gptr.brxt` on tag `v1.5.0`). Needs gptr 1.0.0 or later (plan mode needs 1.2.0 or later, recording 1.3.0). |
| **BioMCP for Biorouter** (`biorouter-biomcp`) | Entity-centred biomedical search with BioMCP 0.9.3 (genes, variants, drugs, trials across ClinVar, MyVariant, ClinicalTrials.gov, OncoKB and more); replaces ClinicalVariantAgent. | https://github.com/BaranziniLab/biorouter-biomcp | Each data source's own terms apply. |
| **Open Computer Use for Biorouter** (`biorouter-open-computer-use`) | Fallback desktop control on Open Computer Use 1.1.5 where the built-in Biorouter Copilot does not work (for example Linux with at-spi2-core older than 2.52). | https://github.com/BaranziniLab/biorouter-open-computer-use | Needs Biorouter 1.94.6 or later. |

During the compatibility period, marketplace cards and download links use the pinned legacy releases. Renamed extension ids have one map in `crates/biorouter/src/config/extension_renames.json`, mirrored in `ui/desktop/src/utils/extensionRenames.ts` and consumed by the registry generator and catalog checker. Keep each row for as long as historical tool names exist. A sole install uses the legacy name in durable config and saved rosters for older clients. Current clients show its new name and retain the selected stored id for removal. Separate installations keep separate names and exact approvals. A positive decision crosses spellings only when the configured, saved and running implementations match. Restrictions apply to both names. Removal keeps historical roster entries whose full launch configuration matches the survivor. Startup reconciles configuration under the package lease and leaves install directories and dependency environments in place. See [Extension id renames](docs/extensions/extension-renames.md).

**One archive entry rule for every `.brxt` installer.** The transaction, browser installer, desktop file installer and updater read a single checked map of files. Local records start at zero, are contiguous through the central directory, and agree with their central headers. Streaming records require a matching data descriptor. The limits are 8,192 entries, 16,384 distinct file and folder paths, and a 256 MiB expansion budget including 4 KiB per distinct explicit or implicit folder. Files must have plain relative ASCII names and distinct filesystem paths. Stored and deflated entries must match their checksum and size, and their data must consume the complete recorded stream. Folders must have empty contents. Rust uses flate2 with zlib-rs. Both readers run the shared `crates/biorouter/src/extension_install/archive_entry_cases.json` table. Validate and extract from the same map, resolve all targets before writing, write each file as a new file, read it back, and restore the install folder on failure. See [The archive entry rule](docs/extensions/installing-an-extension.md#the-archive-entry-rule).

### Skill packs (`biorouter-skills`, 132 skills)

The tracked source of truth for every BAAM extension and skill, active or not, is `landing/catalog/` (`extensions.json`, `skills.json`, the mirror of biorouter-skills `catalog.json`, and `jobs.json`), checked by `landing/scripts/check-catalog.mjs`; see [`docs/extensions/baam-catalog.md`](docs/extensions/baam-catalog.md). The 28 active extensions also include the 19 BRXT adapters, which are not listed one by one here. The list below is older and only illustrative.

All skills are published as releases of **`BaranziniLab/biorouter-skills`** (asset path `releases/download/skill-<id>/<id>.zip`). Grouped by category in `registry.json`:

- **Core** (9): `scientific-research`, `taste-skill` (frontend design), `anti-ai-writing`, `ggplot-visualization`, `r-scripting`, `python-scripting`, `ralph`, `superpowers`, `ucsf-hpc`.
- **Developer** (8): `code-review`, `code-simplifier`, `commit-commands`, `skill-creator`, `hookify`, `code-modernization`, `playground`, `frontend-design`.
- **Biomedical** (~68): genomics/omics + clinical bioinformatics skills, e.g. `single-cell`, `variant-calling`, `differential-expression`, `pathway-analysis`, `spatial-transcriptomics`, `proteomics`, `metabolomics`, `chip-seq`, `atac-seq`, `crispr-screens`, `phylogenetics`, `clinical-biostatistics`, `clinical-databases`, `multi-omics-integration`, `workflows`, etc. See `registry.json` for the full list.

### Workflows

- **biorouter-workflows** — shareable workflow YAML definitions (e.g. `ehr-diabetes-dashboard.yaml`, referenced from `baam.html` via `raw.githubusercontent.com`). GitHub: https://github.com/BaranziniLab/biorouter-workflows (the `Broccolito/biorouter-workflows` URL in `baam.html` 301-redirects to the BaranziniLab repo).

> Maintenance note: the authoritative, always-current catalog of extensions and skills is `landing/registry.json` in this repo (formerly the `biorouter-landing` repo). When agents/skills are added or versions change, that file (not this section) is the source of truth — re-derive this section from it if it drifts.

### Native Biorouter Copilot

**The engine is agent-desktop, VENDORED, not cloned** (since 1.94.6;
[design](docs/design/copilot-agent-desktop.md), AD-01 to AD-06). `vendor/agent-desktop/source/`
is the Apache-2.0 upstream at `pin.json`'s tag and commit, **unmodified** (no `patches/`),
limited to what a build reads (`INCLUDED` in `scripts/vendor-computer-use-source.py`;
`crates/ffi` is in it because the workspace lists it as a member). `source-manifest.json`
hashes every file and the build verifies it both ways before and after cargo runs;
`scripts/check-vendored-computer-use.sh` (the CI guard) also checks committability,
`-text`, that `Cargo.lock` locks no network client (AD-20) and that `DEPENDENCIES.txt` lists
exactly the locked crates. `scripts/computer-use-runtime.py build <target>` runs cargo with the
repository's 1.92 (`RUSTUP_TOOLCHAIN`), `--locked` and path remapping; darwin builds on macOS
(`Biorouter Copilot.app`, bundle id `org.biorouter.computer-use`, minimum macOS 13.0), and
linux and win32 build in the pinned `rust:1.92-bullseye` container through
`scripts/build-computer-use-helper-cross.sh` (`cross_copilot_helper` in `cross-env.sh`; no Go,
no Swift). ⚠ At the 13.0 floor one upstream Objective-C deprecation fails the bridges'
`-Werror`; the build keeps it a warning with clang's `CCC_OVERRIDE_OPTIONS` rather than
patching the vendored tree. `verify` reads the binaries themselves (Mach-O minimum, ELF glibc
floor and libraries, PE subsystem and MinGW imports), and `contract` runs `version` and a
refused bare reference with no desktop access. **Open Computer Use, the engine before it, is
retired** (1.94.6, AD-18): `vendor/computer-use/` and every OCU-only script are deleted, the
naming guard (`scripts/check-computer-use-naming.sh`) accepts that name only as retired and
refuses the engine's own name in the interface, prompts and built-in skills, and on macOS the
daemon ends, once at start, a leftover OCU agent of THIS installation, matched by its exact path
(`computer_use::retired`, AD-19).

**The wrapper** (`crates/biorouter-mcp/src/computer_use/`, AD-07 to AD-15) runs ONE engine
command per operation, never `agent-desktop mcp`: `plan.rs` is the only place a command line is
built (model strings only as `--flag=value` or after `--`, `--headed` only where the AD-11 table
says, never `--cdp`/`--force`/`--trace`), `runner.rs` spawns it (cleared environment, the task's
own `AGENT_DESKTOP_HOME`, text on stdin, 16 MiB cap, deadline + 5 s, Stop = SIGTERM, 1 s for
the release guard, then SIGKILL of the group). ⚠ Windows has no graceful signal for a windowless
console process, so Stop ends the job at once and the release guard never runs; after a stopped
or timed out physical command the wrapper lifts any mouse button the system still reports down
(`release_held_buttons` in `runner.rs`), or a stopped drag would leave the button held. ⚠ On macOS the spawn is `posix_spawn` with
`responsibility_spawnattrs_setdisclaim` (AD-04), so TCC grants belong to `Biorouter Copilot.app`
and never to Biorouter itself; it fails closed rather than spawning normally. `guard.rs` holds
the AD-12 refusals (Biorouter's own pids, ancestors, install folder and bundle ids; security
prompts; terminals; privacy settings; lock screen; secure input), `render.rs` frames app text as
untrusted, and `mod.rs` keeps each chat's references per task generation (a reference this task
never observed is refused before the engine is even located). Tests: `cargo test -p
biorouter-mcp --lib computer_use` (a fake engine script, no desktop) and, with
`BIOROUTER_COMPUTER_USE_DIR` naming a built payload, `-- --ignored` checks every option the
wrapper writes against the pinned engine's `--help` and runs it through the disclaimed spawn.

`computercontroller` — the extension key Biorouter Copilot kept for config
compatibility — exposes thirteen native tools: the ten earlier names (`list_apps`,
`get_app_state`, `click`, `perform_secondary_action`, `scroll`, `drag`, `type_text`,
`press_key`, `set_value`, `screen_capture`, now with reference arguments such as `@s1abc:e4`)
plus `find_elements`, `wait_for` and `open_app`. A restricted `available_tools` list never
gains the three new names. The native engine owns all desktop observation/control; Developer
has no capture or control tool, and the secret guard refuses a shell that starts the Copilot
engine. `webdocuments` owns web/document/cache utilities.

The host obtains one Biorouter Copilot grant per request: **Allow** (look and control) or look
only (`ComputerUseConsent::approve_with`, `permit_for`; the classifier `grant_for_call` is
`contract::grant_for`, shared with the wrapper, which refuses an act call again unless the
dispatch meta carries `computer_use_grant: act`). Under look only an act call fails at once
with `LOOK_ONLY_REFUSAL` and no second card. Every surface asks the same way (AD-10): the
desktop card (`components/copilot/CopilotControl.tsx`) offers Allow, Only let it look and Cancel,
`ComputerUseStatus.grant` says what holds while active, `POST /agent/computer_use/consent` takes
`grant` (⚠ absent means `act`, so an older client keeps its meaning), and the CLI and TUI ask
Deny, Only let it look or Allow (the TUI also Cancel), starting on Deny. Setup's **Request access**
(`POST /agent/computer_use/setup/request`, user-action proof only) runs the engine's
`permissions --request` through the disclaimed spawn, so macOS's own prompts name Biorouter
Copilot; ⚠ the engine also asks for Automation of System Events, which Copilot does not use, and
setup says the person may refuse it. Respect Stop/revoke, avoid retry loops and script
fallbacks, refresh stale state, and verify outcomes. Private/public chats retain separate
observations and consent. Pause before private-to-public handoff because the physical desktop is
shared. Routing between Copilot and the Biorouter Browser is one sentence,
`contract::ROUTING_SENTENCE`, which `browser_extension::COPILOT_ROUTING_SENTENCE` re-exports.
See [the design](docs/design/copilot-agent-desktop.md) for the acceptance gates, including live
macOS permission attribution and real-app drag and drop.

**Fixture acceptance** ([`docs/testing/copilot-fixture-acceptance.md`](docs/testing/copilot-fixture-acceptance.md)):
`crates/biorouter-mcp/tests/computer_use_fixture.rs` (ignored by default) drives a fixture app
through `ComputerControllerServer` with the dispatch meta the consent gate attaches, and reads
every outcome from the app's own state file, never from a tool's report: typing, clicking,
checking, look only and password refusals, a list reordered by drag, text dragged into a second
window, scrolling, and Stop mid-drag with no button left pressed. One set of names and state keys
across `scripts/copilot-fixture-gtk.py`, `copilot-fixture-winforms.cs` (compiled to its own
executable: ⚠ a PowerShell host is a terminal to Copilot, which refuses to type into it) and
`copilot-fixture-macos.swift`. `computer-use-native.yml` runs the Linux and Windows drives in its
release gate; macOS hosted runners cannot grant Accessibility to the Copilot bundle, so there it
only builds the fixture. Measured 2026-11-20: the GTK drive passes four runs in four on Ubuntu
24.04 arm64 in Docker (Xvfb, openbox, at-spi2-core 2.52), so drag and drop within an app and
between two windows works on X11; the Windows and macOS drives are not yet run.
