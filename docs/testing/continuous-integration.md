# Continuous integration: what runs when

> **What this is.** The map of the GitHub Actions checks on this repository: which jobs run on a
> pull request, after a merge to `main`, nightly and on a release, how long each takes, and why
> the pull request set is smaller than the `main` set.
> **Status:** Current (layout of 2026-11-13; superseded `main` runs cancelled since 2026-11-14;
> website only changes run no Rust since 2026-12-03; the first-request budget on the macOS and
> Windows full suites since 2026-12-18).
> Times are measured on the pull request run that
> introduced the layout (#498, head f536dcb7e) unless marked otherwise.
> **Audience:** developers and agents who push pull requests, and maintainers who change
> `.github/workflows/`.

Until 2026-11-13 a pull request's CI took 60 to 90 minutes and often more: one `test` job per
OS ran the whole Rust workspace in sequence, and the macOS one alone took 58 minutes median.
Only two pull requests merged in five hours during a merge campaign, so the owner asked for pull
request CI under 20 minutes without dropping coverage silently. This page records the layout
that came out of that, what each job costs, and where every check that left the pull request
set runs now.

## Measured before the change

From 96 completed runs (22 Rust and 23 Frontend pull request runs among them), 2026-11-13. Full
tables: the orchestration notes `ci-timings-2026-11-13.md` outside the repository.

| Job (old layout) | Pull request run time, median / max (min) | Where the time went |
|---|---|---|
| `test (macos-latest)` | 57.8 / 90.3 | 45.5 min compiling lib and bin tests (7.7 on ubuntu: the 3-core, 7 GB arm64 runner is outgrown by the `biorouter` test crate), 10.6 running them, 8 min rebuilding 138 crates for a `-p biorouter` step |
| `test (ubuntu-latest)` | 43.4 / 63.2 | lib + bins 15.0, integration binaries 15.7, host clippy 4.7 (informational), Ollama 3.7, ubuntu socket gate 2.9, all in sequence |
| `test (windows-latest)` | 33.4 / 47.5 | lib + bins 21.0, Ollama 4.7, hostname clippy 3.8 |
| `Unit tests (vitest)` | 23.1 / 28.8 | one job running every vitest file |
| `cross-check (x86_64-pc-windows-gnu)` | 18.5 / 21.6 | check 9.4 and socket gate 8.1, in sequence; its cache restored nothing in 12 of 12 runs |
| `serve` | 11.6 / 21.1 | its own debug build of the CLI and daemon (5.3), plus a lifecycle test the integration step already ran |
| `cross-check (x86_64-unknown-linux-gnu)` | 9.3 / 10.5 | cold check every run |
| `Generated API contract` | 5.8 / 12.1 | its own build of the schema generator |

Queue waits added a median of 2 to 12 minutes per job, with peaks past an hour: the
organisation's plan runs 20 jobs at once, 5 of them on macOS.

## The layout now

### On every pull request

| Check | What it runs | Run time (min) |
|---|---|---|
| `Changed paths` | `scripts/ci/website-only.sh`: does the pull request change only the website? (added 2026-12-03; see below) | not measured |
| `guards` | cross-drift, retired-name, version, Copilot naming, vendored source guards (agent-desktop and whisper.cpp), the dictation fixture budget and build prerequisites, workflow least privilege and action pins, and the website only script's self test and `--check` (added after this was measured). Since 2026-12-17 it also checks the vendored figure libraries against their pin (`scripts/check-vendored-figure-libraries.sh` and its `--self-test`, step "Vendored figure libraries") and that the Vega dry run's Node reference is current (`node scripts/figure-vega-reference.mjs --check`); both need no Rust and take seconds ([Plot figures](../extensions/built-in/plot-figures.md#the-figure-libraries)). Since 2026-12-05 it also runs the BRXT adapter kit's own tests (`scripts/brxt-adapter-kit/tests`) on the dependencies the kit's `uv.lock` pins, in a network namespace holding nothing but loopback (in CI on 2026-12-06 the step took 5.0 and 5.1 minutes on a GitHub-hosted ubuntu runner, against 1.6 on a 16-core developer laptop; nearly all of it is the 382 tests, 299 seconds of test time in one run, and creating the environment from the lock file took under a second. The job stays off the critical path because, in the pull request run, `lib tests (ubuntu)` and each integration shard took 15 to 16 minutes) | about 6 (5.9 and 6.2, measured 2026-12-06; 0.5 before the kit's tests) |
| `cross-check (x86_64-pc-windows-gnu)` | `cargo check --workspace --all-targets` (8.9) and the hostname-call clippy gate (4.1), in the release's docker image | 13.2 |
| `No inheritable sockets (x86_64-pc-windows-gnu)` | the socket gate on the target where the bug lives | 8.1 |
| `lib tests (ubuntu)` | `cargo test --workspace --lib` (9.1) | 10.5 |
| `integration (ubuntu, 1/3)` | bin targets (5.5), Ollama readiness, sandbox integration, a third of `tests/*.rs` offline (5.5) | 12.9 |
| `integration (ubuntu, 2/3)` | a third of `tests/*.rs` offline | 9.8 |
| `integration (ubuntu, 3/3)` | a third of `tests/*.rs` offline (7.6), the generated API contract, the `serve` browser contract, and served dictation in Chromium and Firefox (fake audio, a path prefix; added by #485 after this was measured) | 10.0 |
| `test (ubuntu-latest)` | gate: `Changed paths` and every job above passed | 0.1 |
| `test (macos-latest)` | subset: Seatbelt sandbox, unit and integration | 1.6 |
| `test (windows-latest)` | subset: directory probes, sandbox unit, integration and `bounded_fs`, the console-window test (4.3) | 7.3 |
| `vitest (N/3)` | a third of the vitest files each (`--shard=N/3`) | 10.0 to 11.3 |
| `Static checks` | typecheck, eslint, theme, contrast, token gates, plus the registry generator, documentation and site SEO checks (one job since 2026-11-13; they were measured at 2.4 and 2.9 apart), and since 2026-12-17 the derived figure libraries re-derived offline with the esbuild `npm ci` installed (`node scripts/vendor-figure-libraries.mjs --check-derived` and its `--self-test`) | about 4 *estimated* |
| `BAAM shelf (browser)`, `Preview panel (Electron)`, `Console windows (Windows)` | unchanged | 1.4 to 2.5 |
| `Jupyter AI package` | since 2026-12-21: the Python tests of `integrations/jupyter-ai` against a stand-in for `biorouter acp`, with the versions in `tests/constraints.txt` | about 2 *estimated* |
| `Unit tests (vitest)` | gate: the three vitest shards, `Static checks` and `Jupyter AI package` passed | 0.1 |
| `no-ai-coauthor` | unchanged | 0.4 |

The slowest job sets the floor: about 13.5 minutes for Rust and 13 for Frontend when every job
starts at once, against 77 minutes median before. The run that measured these took 29 minutes
wall for Rust anyway, because its jobs waited 9 to 17 minutes for a runner (see "Runner slots"
below). Path-filtered workflows (`Apps smoke`, `Rebuilt session storage acceptance`, `Biorouter
Copilot native payloads`) still run when their paths change and finish inside that. The last
builds the Copilot engine for every target and, since 1.94.6, drives the GTK and WinForms fixture
apps through Copilot's own tools, drag and drop included, in its release gate
([Biorouter Copilot fixture acceptance](copilot-fixture-acceptance.md)).

**Why the ubuntu work splits this way.** Each job pays its own setup (about 2 minutes) and its
own compile of the workspace crates, so splitting buys less than it looks. The library tests are
one job because compiling them is one long chain (the `biorouter` test crate) whichever tests run
afterwards. The integration binaries are dealt round-robin by name across three shards, so a new
binary lands in a shard the day it is added, and each shard pays the library compile again but
runs a third of the 11 minutes of binaries. All four jobs build with `cargo test --workspace`,
never `-p`, so they resolve features alike and share one dependency cache.

**Why macOS and Windows run a subset.** Their full suites are the slow part of every old run, and
most of what they test is the same code ubuntu tests. What only they can prove is OS behaviour:
Seatbelt, Windows handles and ACLs, the PowerShell and console paths. The subset keeps the suites
whose subject is that behaviour, and `scripts/ci/choose-os-suite.sh` sends a pull request to the
full suite when its diff touches code specific to the OS:

- a `cfg` for the OS inside a changed hunk (the changed lines and three lines of context), not
  anywhere in the file, because shared files such as `session_manager.rs` carry a Windows `cfg`
  somewhere and a whole-file match sent most pull requests to the full suite;
- a code path under `crates/`, `scripts/` or `vendor/` that names the OS;
- the toolchain (`rust-toolchain.toml`, `.cargo/config.toml`), and on Windows the dependency set
  as well (`Cargo.lock`, any `Cargo.toml`), since a C or C++ dependency can build with mingw and
  fail with MSVC.

macOS gets no dependency rule because everyone who works on this repository builds and tests on a
Mac before pushing, so macOS code is compiled and run on every change; Windows code is not, which
is why Windows keeps the wider rule. Replayed against the open pull requests on 2026-11-13, the
dictation engine pull requests went to both full suites, the Crew coding parity pull request to
the full Windows suite (a Windows `cfg` in its change to `crew/authentication.rs`), and the
interface, test-fix and cost pull requests to the subsets.

### A change to the website only

The owner's rule (2026-12-03): a change that touches only the website runs nothing Rust related.
The website is `landing/` (biorouter.ucsf.edu) and `docs/website/` (the docs page's sources). A
change is **website only** when every path it changes is under one of those two folders, at a
folder boundary (`landing-x/` and `docs/websites/` do not count), none of them is a website
file the Rust build reads, and none is a symbolic link or a submodule, before or after the
change. The two Rust tests that walk `docs/` follow a symbolic link, so a link such as
`docs/website/loop -> ..` would lead them anywhere, and a submodule's content is not in the diff.

Some website files are inputs to the Rust build or its tests, so a change to one of them is a
change to Rust and runs everything:

| Files | Read by |
|---|---|
| `landing/registry.json` | `include_bytes!` in `crates/biorouter/src/marketplace.rs` and `marketplace_credits.rs` |
| `landing/credits.json` | `include_bytes!` in `crates/biorouter/src/marketplace_credits.rs` |
| `landing/scripts/fixtures/baseten-catalog.json` | the live catalog tests (`providers/live_catalog.rs`, `tests/baseten_live_catalog.rs`) |
| `landing/scripts/build-provider-catalog.mjs` | a test in `providers/live_catalog.rs` that reads its bounds |
| `landing/marketplace-search.js` | `tests/catalog_search_mirrors.rs`, which reads its thresholds |
| `docs/website/**/*.md` (every Markdown file under `docs/website/`, such as `README.md`; the push filters list `docs/website/*.md` beside it) | two lib tests that walk every `.md` file under `docs/`: `every_link_to_a_serve_decision_names_a_heading_that_exists` in `crates/biorouter-server/src/routes/reply.rs`, and `no_living_doc_names_a_removed_coding_agent_timeout_constant` in `crates/biorouter/src/providers/coding_agent/mod.rs` |

The pages themselves (`docs/website/pages/*.html`, `docs/website/shell.html`) and the rest of
`landing/` stay website only: no Rust code reads them.

Four lists at the top of `scripts/ci/website-only.sh` hold this, and nothing else in the script
names a website folder. The decision, the push filters `--check` expects and the self test's
fixtures are all derived from them:

- `WEBSITE`, the website folders.
- `RUST_READS`, the files and patterns above, written as GitHub path filter patterns.
- `RUST_WALKS`, the Rust code that walks a folder holding website files: the file, the folder,
  and the files it reads there (both tests above walk `docs/` for `**/*.md`).
- `NAMED_NOT_READ`, strings in Rust code that look like a website path, or like a walk of a folder
  holding one, but read no website file, each with its file and the reason.

`--check`, run in `guards`, fails when:

- a Rust source or a Cargo manifest names a website path in a string that `RUST_READS` does not
  count and `NAMED_NOT_READ` does not list. It finds a path written whole in one string, after
  any leading `../`, `/` or format placeholder (`format!("{root}/landing/x")`), and a string that
  is only a website folder or the end of one (`"landing"`, `"website"`, `"docs/website"`), which
  is what a path built with `join` leaves. A path put together any other way is not found, so
  write a website path whole, in one string;
- a file names a folder that holds website files (`docs`, a website folder, or a folder inside
  one), also calls something that lists files (`read_dir`, `WalkDir`, `include_dir!`, `glob` and
  the like), and `RUST_WALKS` lacks that walk;
- a walk in `RUST_WALKS` reaches a website file that `RUST_READS` does not count, whether the
  file exists or is a made up one that stands for a file still to come, or its file no longer
  spells the extension its pattern names;
- a line in any list names something no Rust source names or walks any more;
- the push filters of `rust.yml` and `apps-smoke.yml` are not exactly `'**'`, the website folders
  left out, then `RUST_READS` in order, each pattern with `**/` followed by its form with no
  folder there (`docs/website/*.md` after `docs/website/**/*.md`);
- the wiring in `rust.yml` that makes the rule fail closed is missing (see below).

GitHub's documentation says `**/` matches no folder as well, so the `docs/website/*.md` line only
guards against another reading of it. The script derives that line from the `RUST_READS` line
before it, so it is written by hand nowhere else. It is not a `RUST_READS` entry, so the census
never asks a Rust source to name it: every file it matches, the line before it matches too.

The census has limits:

- It reads only Rust sources (files ending in `.rs`, `build.rs` included) and `Cargo.toml` files.
  It does not read the shell, Python or JavaScript under `scripts/`, the desktop UI build in
  `ui/desktop/`, or the workflows, so a website file one of those reads is not held to the rule.
- It finds a walk only where the folder's name and the call that lists files sit in the same
  file. A walk helper defined in another file, called with the folder's name, defeats it.
- It cannot read a walk's filter, only check that the file spells the pattern's extension, so a
  walk that starts reading `.html` too must say so in `RUST_WALKS`.
- It does not see a walk that starts at the repository root. A search on 2026-12-03 found none
  that reaches the website: the tests that start from the root walk folders such as `crates/`,
  `scripts/`, `.github/workflows/` and `ui/desktop/src/`.

On a website only pull request:

| Check | What happens |
|---|---|
| `Changed paths` | runs `scripts/ci/website-only.sh`, which answers `website_only=true` and prints why |
| `guards` | runs as on every pull request. It installs no Rust toolchain, and it carries the retired-name guard, which site text can trip |
| `cross-check`, `No inheritable sockets`, `lib tests (ubuntu)`, the three `integration` shards | skipped |
| `test (ubuntu-latest)` | runs, and passes when `Changed paths` and `guards` passed; it counts the skipped jobs as passing |
| `test (macos-latest)`, `test (windows-latest)` | skipped. A job skipped by its own `if:` reports as passing for a required check |
| `Unit tests (vitest)` and the rest of `Frontend` | unchanged. `frontend.yml` runs the site's own checks (registry, catalogs, documentation, SEO metadata, the BAAM shelf in a browser) and builds no Rust |
| `no-ai-coauthor` | unchanged |
| `Apps smoke` and the other path filtered workflows | their pull request filters name no website path, so they do not start |

So all five required checks report. That is why the `pull_request` trigger of `rust.yml` has no
path filter and must never get one: a workflow that never starts leaves its required checks
pending forever, and every merge waits on them.

On a push to `main` whose every path is website only, `rust.yml` and `apps-smoke.yml` start no
run at all. Their `on.push.paths` lists `'**'`, leaves out `landing/**` and `docs/website/**`,
and then puts back the files and the pattern above, the Markdown pattern as
`docs/website/**/*.md` and again as `docs/website/*.md`. A run that never starts cannot cancel an
older `main` run either. A path filter cannot see a path's mode, so a push of only a symbolic link
under a website folder starts no run either. The pull request that brought it ran every Rust job,
and the nightly runs them whatever the pushes did.

`'**'` matches dotted paths such as `.github/` and `.cargo/` as well. That rests on GitHub's
documentation, not on a run of ours. Its filter pattern cheat sheet defines `**` as zero or more
of any character, and its table of file path patterns says `'**'` is the default when a workflow
has no path filter.

Three workflows still run on such a push:

- `Frontend` is not path filtered, so a website push still cancels an older `main` run of
  `Frontend`.
- `no-ai-coauthor` runs as on every push.
- `deploy-landing.yml` publishes the site. Its `check` job now runs the retired-name guard before
  every deploy, because `rust.yml`'s `guards` no longer sees such a push.

The rule fails closed. The Rust jobs skip only on an answer of exactly `true`, and they ask
`!cancelled()`. So when `Changed paths` fails before it answers, times out or is skipped (every
event but a pull request), its answer is empty and every job runs.

`test (ubuntu-latest)` needs `Changed paths` as well, so a failed `Changed paths` always turns
the gate red. That covers one corner: the script answers `true` and a later step of the job then
fails. The Rust jobs can still skip then, and the gate, not the skipped jobs, is what blocks the
merge.

`--check` holds this wiring. It reads `rust.yml` by line with the Python standard library, so the
runner needs no YAML module, and fails unless:

- `changes` exists, runs only on a pull request (`if: github.event_name == 'pull_request'`), has
  a step with `id: decide` that runs the script and nothing else, and outputs
  `website_only: ${{ steps.decide.outputs.website_only }}`;
- every job but `changes`, `guards` and the gate, which is every job that builds or tests Rust,
  needs `changes`, and its `if:` joins `!cancelled()` and
  `needs.changes.outputs.website_only != 'true'` to the rest with `&&`;
- the gate `test (ubuntu-latest)` asks `!cancelled()`, needs `changes`, `guards` and every ubuntu
  job that builds or tests Rust on a pull request, and its step reads `${{ toJSON(needs) }}`,
  tests `.value.result != "success" and .value.result != "skipped"` and has an `exit 1`, so it
  fails unless each of them succeeded or was skipped;
- the workflow's `env:` sets `CI_FULL_SUITE` once, to
  `${{ github.event_name != 'pull_request' || contains(github.event.pull_request.labels.*.name, 'ci:full') }}`;
  no job sets its own, in an `env:` or by an assignment such as a write to `$GITHUB_ENV`; and
  every `env.NAME` an expression reads is a name some `env:` in the file sets, or a step writes
  to `$GITHUB_ENV`. `website-only.sh` and `choose-os-suite.sh` read `CI_FULL_SUITE` from the
  environment, and the ubuntu socket gate and host clippy steps read `env.CI_FULL_SUITE`, so
  without it the `ci:full` label is ignored with no error. That `website-only.sh` itself reads it is held by its self
  test's `ci:full` case;
- the `pull_request` trigger has no path filter.

The nightly `cross-build-nightly` and `windows-native-dictation` take the same wiring, with no
change to when they run: `changes` is skipped on a schedule and a dispatch, and their
`!cancelled()` runs them anyway. So the rule has no exceptions to keep.

The script's `--self-test`, in `guards` as well, holds the decision and all of `--check`. For
`--check` it builds a throwaway repository with copies of both workflow files and seeds one fault
at a time:

- in Rust code: a new site path in a string (after `../`, after a format placeholder, inside
  `concat!`), a site folder or its end passed to `join`, a site path in a Cargo manifest, a new
  walk of `docs/`, of a website folder and of a folder inside one, one through `include_dir!`,
  and a walk whose file no longer spells its extension;
- in the lists: a line no Rust source names or walks any more, a copy of the script whose
  `RUST_READS` lacks the Markdown pattern the two walks need, and a `RUST_READS` line outside the
  website;
- in the push filters: a missing line, a reordered line, the derived `docs/website/*.md` line
  dropped, no filter at all;
- in the wiring: `needs: changes` dropped from a Rust job and from a nightly one, `!cancelled()`
  dropped from a Rust job's `if:`, the website test written another way or put inside an `||`, a
  Rust job and `changes` each dropped from the gate's needs, the gate's `!cancelled()` and its
  `exit 1` removed, its `${{ toJSON(needs) }}` replaced by an empty object, its result test
  weakened to failures only (so a cancelled job would pass), `changes` running on every event,
  answering without the script, running it in a step not named `decide` or outputting another
  step's answer, a new job with none of the wiring, and a path filter on `pull_request`;
- in `CI_FULL_SUITE`: renamed in the workflow's `env:`, its `ci:full` half dropped, set again by
  the `changes` job, and read by the steps under another name.

`--check` must fail on each, with the matching message, and pass on the unseeded copy. A seeded
edit that changes nothing fails the self test too, so no case can pass by proving nothing.

The script answers `false` for any event but a pull request, a pull request labelled `ci:full`,
a base commit it cannot resolve, a diff it cannot read, an empty diff, a line of the diff it
cannot parse, a path git has to quote (a byte outside printable ASCII, a double quote or a
backslash; a space is not quoted), and a symbolic link or a submodule anywhere in the change.
It reads the diff with `git diff --raw --no-renames`: `--no-renames`, so a file moved from
`crates/` into `landing/` lists its old path too, and `--raw`, so it sees each path's mode before
and after the change. Mode `120000` (a symbolic link) or `160000` (a submodule) on either side
makes the path code, with a reason line in the log. Its self test, in `guards`, holds each of
these rules. For the modes it adds a symbolic link under `docs/website/` and under `landing/`, a
submodule under `landing/`, changes a website file into a symbolic link and a symbolic link into
a file, and each must answer `false`, while a plain website edit still answers `true`.

The `ci:full` label works as it does on any pull request: label, then push, and every Rust job
runs. Labelling at creation is not enough: `gh pr create --label ci:full` adds the label after
the `opened` event, so the new pull request's first run does not see it (measured 2026-12-05: its
Windows job logged `CI_FULL_SUITE: false`). Add the label and then push, or dispatch the workflow
on the branch with `gh workflow run rust.yml --ref <branch>`, which runs every suite.

One limit is GitHub's, not ours: a push's path filter reads at most the first 3,000 files of its
diff. A push of more files, whose first 3,000 are all website files, starts no run even when a
later file is code. A push of more than 1,000 commits, or one whose diff times out, always runs.
A pull request is decided on its whole diff, and the nightly runs everything whatever the pushes
did.

To replay a decision locally, name the event, the base and the head:

```bash
WEBSITE_ONLY_EVENT=pull_request WEBSITE_ONLY_BASE=<sha>^1 WEBSITE_ONLY_HEAD=<sha> \
  GITHUB_OUTPUT=/dev/stdout scripts/ci/website-only.sh
```

### Every push to `main`, nightly, and on dispatch

Everything a pull request runs (bar `Changed paths`, which runs on pull requests only), with the
integration binaries in ONE job (`integration (ubuntu, 1/1)`, every step of the three shards) and
vitest in one job (`vitest (all files)`), plus:

| Job or step | Why it is not on a pull request |
|---|---|
| full `test (macos-latest)`: lib + bins, Ollama readiness, "Backends declare macOS 12.0", the dictation engine, worker role and supervisor tests (Metal), the first-request budget binaries (their macOS ceilings) | 58 min median on the scarcest runner; see the subset rule above. Also on a pull request labelled `ci:full` |
| full `test (windows-latest)`: lib + bins (with `--timings`), Ollama readiness, the dictation engine, worker role and supervisor tests (the MSVC engine build, M-3), the first-request budget binaries (their Windows ceilings), the MSVC hostname clippy gate | 33 min median; the clippy gate runs on every pull request on windows-gnu. Also on `ci:full` |
| `cross-check (x86_64-unknown-linux-gnu)` (push and dispatch) | compiles what the ubuntu jobs already compile, in the release's bullseye image; the nightly full cross build covers that image too |
| ubuntu leg of the socket gate (in `lib tests (ubuntu)`) | the gate guards a Windows property; the Windows leg runs on every pull request |
| host `cargo clippy --workspace --all-targets` (in `lib tests (ubuntu)`) | informational: it fails only on a compile error, which the cross check and the test builds already catch |
| `cross-build-nightly` (nightly and dispatch) | the full release build of both cross targets, the glibc floor, the runtime-library contract, the dictation self test on bullseye, the old-processor check (DD-12), Windows system DLLs only, capture absent from the daemon (P-10); then `windows-native-dictation` runs the mingw binaries on real Windows under a folder name that is not ASCII (M-1) |

Sharding is for a pull request, where someone waits; on `main` three shards would only hold
three runner slots. `main` runs therefore take about as long as before (the macOS full suite is
still the longest job), and a Windows or macOS failure that the subset could not see turns `main` red after the
merge rather than the pull request. The integration lane of a merge campaign, or whoever merged,
reads `main`'s run after each merge.

To get the full suites on a pull request, add the `ci:full` label and push again. GitHub reads a
pull request's labels from the event that started the run, so re-running an old run does not pick
the label up. Dispatching the `Rust` workflow on a branch also runs everything.

A pull request that changes what a chat's first request carries (the system prompt, a
capability's instructions, a tool description or what a roster offers) moves the first-request
ceilings, kept per OS family. The ubuntu shards run the four budget binaries like any other
integration binary and check the Linux sections on every pull request; the step "cargo test
(first-request budget)" in the macOS and Windows test jobs (`rust.yml:1271` and `:1417`) runs
only on the full suite. So such a pull request needs `ci:full`, or its macOS and Windows sections
are first checked on `main`, after the merge. The failing test prints the section to commit;
see [The first-request budget](first-request-budget.md).

### On a release

Unchanged: `scripts/release.sh`, `release-artifact-smoke.yml`, and the GUI package workflows
(`linux-gui-packages.yml`, `windows-gui-packages.yml`, `computer-use-package-acceptance.yml`).
See [the release checklist](../releases/README.md).

### The website deploy

`deploy-landing.yml` publishes `landing/` to GitHub Pages on a push to `main` that touches the
website, once a day and on dispatch: `check` and `baseten-catalog`, then `deploy`, then
`retry-deploy`, which runs only when the deploy step itself failed.

From 2026-12-05 Pages refused about half the deploys after accepting them: `actions/deploy-pages`
logs "Created deployment", then "Deployment failed, try again later.", and the deployment's
status reads `deployment_failed` with no reason. The repository was not the cause, and a fresh
run ten to fifteen minutes later deployed the same commit in two of four tries
([actions/deploy-pages#418](https://github.com/actions/deploy-pages/issues/418) reports the same
sequence elsewhere). So `retry-deploy` waits ten minutes and dispatches one new run of the
workflow on `main`, with the `retry_attempt` input one higher. A push, schedule or manual run gets
at most two automatic retries, and a failed retry 2 stays red. The job holds `actions: write`
only, which is what the dispatch endpoint needs; `GITHUB_TOKEN` may start the run because
`workflow_dispatch` is one of the two events it is allowed to trigger.

- It does not run when a check failed, when an earlier step of `deploy` failed (the job outputs
  the deploy step's own outcome) or when the run was cancelled.
- While it waits, the run still holds the `pages` concurrency group. GitHub keeps one pending
  run per group, so when a push arrives during the wait or while the retry is pending, the later
  of the two runs replaces the earlier one. The run that goes ahead deploys the newest `main`.
- Never re-run a failed `deploy` in place. The rerun uploads a second `github-pages` artifact
  into the same run and `deploy-pages` refuses a run with two (all three such reruns on
  2026-12-05 and 2026-12-06 UTC failed that way). Dispatch the workflow instead, leaving
  `retry_attempt` at 0.

## Required checks and the gate jobs

Branch protection on `main` requires five check names: `test (ubuntu-latest)`,
`test (macos-latest)`, `test (windows-latest)`, `Unit tests (vitest)` and `no-ai-coauthor`
(strict mode off). Renaming any of them blocks every merge, because a required check that never
reports leaves the pull request waiting forever.

Two of the five are now gate jobs rather than test jobs. `test (ubuntu-latest)` fails unless
`Changed paths`, `guards`, both cross jobs, `lib tests (ubuntu)` and every integration job passed;
`Unit tests (vitest)` fails unless every vitest job, `Static checks` (which carries the
registry generator checks) and, since 2026-12-21, `Jupyter AI package` passed. Before, only the test jobs themselves were required, so a pull request with a
red retired-name guard, a red cross check or a type error could merge as soon as auto-merge saw
the five required names green. A gate uses `if: ${{ !cancelled() }}`, not `always()`, so a
cancelled run does not leave it queued holding a concurrency group, and it counts as passing a
job that a `schedule` run skips by design, and every Rust job a website only pull request skips
(see "A change to the website only").

`BAAM shelf (browser)`, `Preview panel (Electron)` and `Console windows (Windows)` stay outside
the gate, as informational checks.

## Runner slots

The organisation's plan runs at most 20 jobs at once across all its workflows, 5 of them on macOS,
and a job that finds no free slot waits in the queue. The first run of this layout (#498's own,
2026-11-13 23:18 to 23:48 UTC) found the repository at exactly 20 running jobs in every
two-minute sample for its first 20 minutes, most of them belonging to `main`-branch runs still on
the old layout; its ubuntu jobs waited 9 to 17 minutes to start. So past a point, splitting a run
into more jobs makes it slower, not faster, and the cheapest minutes to win are slots:

- `main` and nightly run the integration binaries and vitest as one job each rather than shards.
- The registry generator checks run inside `Static checks` rather than in a job of their own.
- `no-ai-coauthor` runs on pull requests and on pushes to `main`, not also on every push to a
  pull request's branch, where it answered the same question twice.

- A newer push to `main` cancels the older `main` run (below).

A pull request's run holds 19 jobs (11 Rust, 8 Frontend) and a `main` run 15 (9 and 6), the
latter's macOS and Windows full suites holding their slots for about an hour and half an hour.
A website only pull request's Rust run holds 3 (`Changed paths`, `guards` and the gate), and a
website only push to `main` starts no Rust run at all.

## A newer push to `main` cancels the older run

Since 2026-11-14, by the owner's ruling, the workflows that test every commit (`Rust`,
`Frontend`, `Apps smoke`, `Rebuilt session storage acceptance`) cancel their older `main` run,
running or still queued, when a newer push to `main` starts one, exactly as a pull request's new
push already cancelled its older run. During a burst of merges each push used to start a full run
that nothing cancelled, and those runs held most of the organisation's 20 slots while pull
requests queued behind them. Since 2026-12-03 a push that changes only the website starts no
`Rust` or `Apps smoke` run, so it cancels neither; it still starts `Frontend`, which cancels an
older `main` run of `Frontend`.

The cost: **an intermediate `main` commit can end up with no CI result of its own.** When `main`
turns red after several merges, the newest run says something broke but not which merge broke
it. To find out, run CI on the earlier commits. Do not re-run the cancelled `main` run itself: a
re-run joins the same `main` concurrency group and cancels whatever `main` run is in progress,
and the next push cancels it in turn. Dispatch on a throwaway branch instead; a dispatched run is
keyed by its own run id, so it cancels nothing and nothing cancels it:

```bash
sha=<the earlier commit>
git push origin "${sha}:refs/heads/ci-bisect-${sha:0:9}"
gh workflow run rust.yml --repo BaranziniLab/biorouter --ref "ci-bisect-${sha:0:9}"
```

(`"${sha}:refs/..."` with braces: in zsh `$sha:r` is a path modifier.) A dispatch runs every job,
the full macOS and Windows suites included. Delete the branch afterwards.

What is never cancelled by a push: the nightly schedule, a manual dispatch, the release and
package workflows (`release-artifact-smoke.yml`, the GUI package workflows), and the website
deploy once it is running (`deploy-landing.yml`, its own `pages` group; a deploy still waiting
in that group is replaced by a later one, see "The website deploy").

## Caches

The repository has a 10 GB cache ceiling, evicted least recently used, and on 2026-11-13 it held
9.47 GB, all written by `main`. Every writer saves from `main` only (`save-if`), because a
branch-scoped copy can only be read by its own branch and evicts the shared ones.

- `v0-rust-ubuntu-latest-test-…`: written by `lib tests (ubuntu)` on `main`, read by it and the
  three shards (`shared-key: ubuntu-latest-test`). The key is the one the old `test` job wrote,
  so the switch needed no cold start.
- `v0-rust-macos-latest-test-…` and `v0-rust-windows-latest-test-…`: the same keys as before,
  written by the full suites on `main`.
- The `serve` (2.0 GB) and `openapi-contract` (1.3 GB) entries are no longer written; GitHub
  drops them after a week unread, which leaves room under the ceiling.
- The cross-check jobs carry no cache. Theirs never survived to be read.
- `main`'s single integration job reads the shared ubuntu key without writing it, like the shards.

## Where things went

Nothing that guarded privacy or security left the pull request set: the privacy census and wiring
binaries, `privacy_ar15_is_retired`, the keyless-daemon binaries and the secret guard's tests run
in the ubuntu shards, the retired-name guard in `guards`, the socket gate and the hostname gate on
windows-gnu, and `no-ai-coauthor` as before.

| Was | Now |
|---|---|
| `serve` job | the serve steps of `integration (ubuntu, 3/3)`, using the executables that job's build made; its `serve_lifecycle` step was a duplicate of the same binary in the offline integration step and is gone |
| `Generated API contract` job (frontend.yml) | a step of `integration (ubuntu, 3/3)`, which runs `target/debug/generate_schema` instead of building it again |
| `Registry generator` job (frontend.yml) | steps of `Static checks`, run from the repository root |
| `cargo test -p biorouter --test ollama_*` | `cargo test --workspace --test ollama_*`, the same tests without the 124-crate rebuild |
| hostname clippy gate on MSVC, every pull request | windows-gnu on every pull request, MSVC on `main` and nightly |
| the cross-check cache step | removed (0 restores in 12 runs) |

## Changing the workflows

- A new OS-specific step belongs in the subset only if its subject is OS behaviour; otherwise put
  it under the full-suite condition (`steps.suite.outputs.full == 'true'`). A pull request that
  carries workflow steps written for the old matrix (`matrix.os == 'macos-latest'`, `runner.os ==
  'Windows'` inside the `test` job) has to move them into `test-macos` or `test-windows`.
- A new job in `rust.yml` that builds or tests Rust takes `needs: changes` and
  `if: ${{ !cancelled() && needs.changes.outputs.website_only != 'true' }}`, keeping any condition
  it already has, so a website only pull request skips it and a failed `Changed paths` does not.
  `--check` in `guards` fails until it does. Rust code that reads a new file under `landing/` or
  `docs/website/` puts that file in `RUST_READS` in `scripts/ci/website-only.sh` and in the push
  filters of `rust.yml` and `apps-smoke.yml`, and Rust code that walks a folder holding website
  files gets a line in `RUST_WALKS` as well; `--check` fails until they all agree.
- A new ubuntu test job reads the shared cache with `save-if: "false"`; only `lib-tests` writes
  it, so four jobs never race to write one key. Keep `cargo test --workspace`, never `-p`, or the
  job rebuilds the dependencies it should have restored.
- A new required check needs the owner's branch protection change. A job that only has to block a
  merge can join a gate's `needs` instead.
- vitest commands are read by `ui/desktop/src/test/vitestIsolation.test.ts`, which hands each one
  to vitest's own parser, so write literal flags (`--shard=2/3`), not `${{ }}` expressions.
- Every workflow holds a top-level `permissions:` block that writes nothing. The repository's
  default workflow token has been read-only since 2026-11-30, but that is a repository setting,
  not part of the tree, so the block is what keeps each workflow least privilege. A job that
  writes (a release, a Pages deploy) names the scope in its own `permissions:` block, as
  `deploy` in `deploy-landing.yml` and `windows-runtime` in `release-artifact-smoke.yml` do,
  and so does a job that starts another run (`retry-deploy`, `actions: write` and nothing else).
- Every action is named by its full commit SHA with the release it carries,
  `uses: actions/checkout@<40-character SHA> # v4.4.0`, and so are the BRXT adapter kit's
  workflow templates. Resolve the SHA from the tag with `gh api` (a tag can point at a tag
  object; follow it to the commit), never from memory. `scripts/check-workflow-hardening.py`
  enforces both rules in `guards` and in `just check-everything`, and its `--self-test` shows
  each rule refusing what it should.
- Dependabot (`.github/dependabot.yml`) checks the pinned actions weekly and opens one grouped
  pull request that moves each SHA and its `# vX.Y.Z` comment together, with at most two open at
  a time. It scans `.github/workflows`, not the composite actions under `.github/actions` or the
  BRXT adapter kit's templates, so a pin there still moves by hand.

## Related documentation

- [Process-global state in the Rust workspace](process-global-state.md): why some integration
  binaries must run in their own process
- [The first-request budget](first-request-budget.md): the budget binaries, their per-OS
  ceilings and how to change one
- [Debugging Biorouter on Windows](../desktop-ui/debugging-on-windows.md): reading a Windows CI
  failure from a Mac
- [How browser-served Biorouter is built](../deployment/serve-architecture.md): what the serve
  steps assert
- [How this documentation is organized](../organization.md)
