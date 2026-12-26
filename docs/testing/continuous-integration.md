# Continuous integration: what runs when

> **What this is.** The map of the GitHub Actions checks on this repository: which jobs run on a
> pull request, after a merge to `main`, nightly and on a release, how long each takes, and why
> the pull request set is smaller than the `main` set.
> **Status:** Current (layout of 2026-11-13; superseded `main` runs cancelled since 2026-11-14;
> website only changes run no Rust since 2026-12-03; the first-request budget on the macOS and
> Windows full suites since 2026-12-18; weighted shards and one Windows GNU container since
> 2026-12-21; two library jobs, one Windows GNU pass and one build for the Windows subset's
> transfer and hostname tests since 2026-12-22; three Vitest shards on `main` too since 2026-12-25;
> each library job builds only its own part since 2026-12-26).
> Times in "The layout now" come from pull request runs of 2026-12-13 to 2026-12-22, before the
> changes of 2026-12-21 and 2026-12-22, and from the first hosted run after them (`Rust` run
> 51072592747 and `Frontend` run 51072592667, pull request #727, 2026-12-22). That run took the full
> Windows suite, so the Windows subset's new time is still an estimate and says so.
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

All times are without queue waits. "Before" is each job's median and range over 13 pull request
runs of the `Rust` workflow and 3 of `Frontend`, 2026-12-13 to 2026-12-22, successful jobs only.
"First run" is the one run named above, whose dependencies were partly rebuilt ("What the first run
took" below).

| Check | What it runs | Before 2026-12-21 (min) | First run after (min) |
|---|---|---|---|
| `Changed paths` | `scripts/ci/website-only.sh`: does the pull request change only the website? (added 2026-12-03; see below) | 0.2 | 0.2 |
| `guards` | cross-drift, retired-name, version, Copilot naming, vendored source guards (agent-desktop and whisper.cpp), the dictation fixture budget and build prerequisites, the Docker image's Rust build and, since 2026-12-22, the files its web build reads (`scripts/check-docker-build.sh`), workflow least privilege and action pins, and the website only script's self test and `--check`. Since 2026-12-21 it also tests the scripts that decide what a pull request runs: the suite chooser, the shard deal, the Windows GNU wrapper, the macOS test command, the `protoc` retry and the Copilot naming guard, and since 2026-12-22 the split of the library tests. Since 2026-12-17 it also checks the vendored figure libraries against their pin (`scripts/check-vendored-figure-libraries.sh` and its `--self-test`, step "Vendored figure libraries") and that the Vega dry run's Node reference is current (`node scripts/figure-vega-reference.mjs --check`); both need no Rust and take seconds ([Plot figures](../extensions/built-in/plot-figures.md#the-figure-libraries)). Since 2026-12-05 it also runs the BRXT adapter kit's own tests (`scripts/brxt-adapter-kit/tests`) on the dependencies the kit's `uv.lock` pins, in a network namespace holding nothing but loopback (in CI on 2026-12-06 the step took 5.0 and 5.1 minutes on a GitHub-hosted ubuntu runner, against 1.6 on a 16-core developer laptop; nearly all of it is the 382 tests, 299 seconds of test time in one run, and creating the environment from the lock file took under a second. The job stays off the critical path, because the library jobs and each integration shard take longer) | 6.2 (6.0 to 6.3) | 6.1 |
| `cross-check (x86_64-pc-windows-gnu)` | every target of the workspace compiled, tests included, and the hostname gate on what that compiles, in one Clippy pass in the release container | 16.1 (12.2 to 19.1) as a check (11.0) and then a Clippy (4.9), with a container for each | 12.7 |
| `No inheritable sockets (x86_64-pc-windows-gnu)` | the socket gate on the target where the bug lives, and since 2026-12-22 the hostname gate on the code that ships | 10.3 (7.9 to 11.9) | 11.7 |
| `lib tests (ubuntu, biorouter)` | runs the unit tests of the `biorouter` crate (`cargo test --workspace --lib`; since 2026-12-26 it builds no other crate's tests) | 18.9 (15.0 to 36.4) as one job for both parts, 17.4 of it building and running the tests; the longest carried `ci:full` and spent 12.2 on the two gates that label adds | 14.2 |
| `lib tests (ubuntu, others)` | the same command, for every other crate's | in the row above | 17.9 |
| `integration (ubuntu, 1/3)` | bin targets (5.0), Ollama readiness, sandbox integration, a share of `tests/*.rs` offline (7.5) | 14.8 (11.2 to 25.2) | 14.9 |
| `integration (ubuntu, 2/3)` | a share of `tests/*.rs` offline (15.6) | 17.4 (11.4 to 21.9) | 18.0 |
| `integration (ubuntu, 3/3)` | a share of `tests/*.rs` offline (16.2), the generated API contract, the `serve` browser contract, and served dictation in Chromium and Firefox (fake audio, a path prefix) | 20.2 (15.7 to 22.9) | 18.3 |
| `test (ubuntu-latest)` | gate: `Changed paths` and every job above passed | 0.1 | 0.1 |
| `test (macos-latest)` | subset: Seatbelt sandbox, unit and integration | 1.7 (1.0 to 2.1); the full suite 87.5 in one run | the full suite, 71.8 |
| `test (windows-latest)` | subset: directory probes, sandbox unit, integration and `bounded_fs`, the console-window test (4.6), and the transfer coordinator's test (8.4), the last two built together since 2026-12-22 | 16.0 (12.2 to 20.3); the full suite 39.8 to 49.2 in three runs | the full suite, 52.0; the subset is not measured yet |
| `vitest (N/3)` | one of three groups of files, dealt by the time they take (`--shard=N/3` with `vitest.shard.config.mts`) | 9.2 to 21.1 with vitest's own split | 16.5, 13.0 and 17.1 |
| `Static checks` | typecheck, eslint, theme, contrast, token gates, plus the registry generator, documentation and site SEO checks (one job since 2026-11-13; they were measured at 2.4 and 2.9 apart), and since 2026-12-17 the derived figure libraries re-derived offline with the esbuild `npm ci` installed (`node scripts/vendor-figure-libraries.mjs --check-derived` and its `--self-test`), and since 2026-12-25 the test that holds the Vitest shards together | 7.3 (7.2 to 7.7) | 5.2 |
| `BAAM shelf (browser)` | the marketplace shelf in a real browser | 5.5 (5.2 to 6.1) | 5.4 |
| `Preview panel and dictation capture (Electron)` | the file preview panel, then audio capture through the built worklet, one job on macOS since 2026-12-21 | 1.8 (1.4 to 2.7) for the panel and 1.8 (1.4 to 2.5) for capture, each with its own setup and its own wait for a Mac | 1.6 |
| `Console windows (Windows)` | no console window opens beside the desktop app | 1.4 (1.3 to 1.5) | 1.5 |
| `Jupyter AI package` | the Python tests of `integrations/jupyter-ai` against a stand-in for `biorouter acp`, with the versions in `tests/constraints.txt` (added 2026-12-21) | did not exist | not measured, about 2 *estimated* |
| `Unit tests (vitest)` | requires all three Vitest shards, `Static checks` and `Jupyter AI package` to pass | 0.1 | 0.1 |
| `no-ai-coauthor` | no commit names an AI co-author | 0.3 | 0.5 |

Queue time, runner size and cache hits vary between runs. In #498 the Rust workflow took 29
minutes, 9 to 17 of them each job's wait for a runner. Path-filtered workflows (`Apps smoke`,
`Rebuilt session storage acceptance`, `Biorouter Copilot native payloads`) still run when their
paths change. The last builds the Copilot engine for every target and, since 1.94.6, drives the GTK and WinForms fixture
apps through Copilot's own tools, drag and drop included, in its release gate
([Biorouter Copilot fixture acceptance](copilot-fixture-acceptance.md)).

**Why Ubuntu splits the tests.** Each runner sets up and compiles the workspace. Two jobs run
the library tests and three divide the eligible integration binaries. All five use
`cargo test --workspace` to resolve the same features and share a dependency cache.

**How the library tests are split.** Both library jobs run the same command. One builds and runs the
tests of the `biorouter` crate, and the other those of every other crate. Cargo starts
`scripts/ci/build-lib-part.sh` in place of `rustc` for each workspace crate and
`scripts/ci/run-lib-part.sh` in place of each test binary, and the two scripts leave out the same
crates. A new crate goes to `others` without an edit, and a part the scripts do not know builds and
runs everything. On `main`, nightly and on dispatch one job, `lib tests (ubuntu, all)`, runs them all.
`scripts/ci/test-run-lib-part.py`, in `guards`, reads the crates and the workflow, and checks that
each library is built and run in exactly one part and that a failing compile or test binary fails its
job.

The jobs do not choose packages, because that would leave the shared cache. Compared as unit graphs on
2026-12-22, `-p biorouter --lib` builds 109 external crates that `--workspace --lib` does not, and
`--workspace --exclude biorouter --lib` builds 9. The compiler wrapper leaves Cargo's plan as it is
and compiles a crate that is left out from an empty file, so main's cache still fits.

What the split saves is running time. In job 157466614567 (run 51004841283, pull request
#725, 2026-12-22) the test binaries ran for 640 seconds: `biorouter` 361, `biorouter-mcp` 141,
`biorouter-server` 73, `biorouter-cli` 49, and the rest about 15. In run 51072592747, the first with
the regex engine and the vault's key derivation optimised for tests, they ran for 435: `biorouter`
184, and in `others` `biorouter-mcp` 127, `biorouter-server` 55, `biorouter-cli` 53 and the rest
about 17.

The two parts did 12.8 and 16.5 minutes of work in that run, and the split stays as it is. Of the 3.7
minutes between them, 2.5 are one build on two runners: the same command took 9.7 minutes in one job
and 12.2 in the other. Only about a minute is the tests, and moving `biorouter-cli`, the smallest
of the three larger crates there, would turn that round rather than close it.

**Why each library job builds only its own part.** Until 2026-12-26 both jobs built every library's
tests, and on pull request #740 that build lost its machine twice in a row: once with "The runner has
received a shutdown signal" and exit code 143, once with "The hosted runner lost communication with
the server". The cause is memory. The tests of the `biorouter` crate are one `rustc` process that grows
to 14,000 MB over several minutes. Cargo built them beside the `biorouter` library (6,700 MB) and then
beside the tests of `biorouter-server` (5,000 MB) and `biorouter-cli` (3,500 MB). A hosted ubuntu
runner has 15,700 or 16,000 MB of memory, 3,071 MB of swap and four processors.

Repeating the step on a throwaway branch on 2026-12-26, with a sample of the memory every second,
gave the numbers below. "Needed" is the memory and swap in use at the peak.

| Build | Builds | Lost | Compile (s) | Lowest memory available (MB) | Most swap used (MB) | Needed (MB) |
|---|---|---|---|---|---|---|
| as it was | 12 | 2 | 402 to 643, and 916 without a cache | 191 to 1,524 | all of it, in every build | 16,780 to 18,580 |
| as it was, with a 16 GB swap file added | 17 | 4 | 395 to 658 | 745 to 1,833 | 4,563 to 7,821 | 18,389 to 22,033 |
| `lib tests (ubuntu, biorouter)` now | 7 | 0 | 284 to 393 | 1,308 to 1,688 | 1 to 403 | 14,304 to 14,414 |
| the same without a cache | 4 | 0 | 495 to 708 | 1,221 to 1,419 | 1 to 663 | 14,566 to 15,025 |
| `lib tests (ubuntu, others)` now | 3 | 0 | 271 to 413 | 8,269 to 8,428 | 0 | 7,555 to 7,714 |
| the same without a cache | 1 | 0 | 539 | 7,177 | 0 | 8,522 |
| `lib tests (ubuntu, all)` now | 11 | 0 | 405 to 699 | 1,727 to 2,911 | 840 to 1,879 | 14,299 to 14,983 |
| the same without a cache | 1 | 0 | 587 | 2,715 | 1,707 | 14,831 |

GitHub places a job on one of two kinds of machine, and the setup log names it ("Cloud: AWS" or
"Azure"). Both builds that were lost as it was ran on AWS, where the swap is compressed memory
(`/dev/zram0`) and adds little. Two of the three AWS builds were lost, and none of the nine on Azure.
The swap file left the kernel room but not the machine: four builds with it stopped answering all the
same, so it was dropped.

On one processor type the `biorouter` part compiles sooner than before: 304 to 325 seconds against
402 on the AWS machines, and 393 against 591 to 643 on an EPYC 7763. So does the `others` part: 271
against 464 and 510 on an EPYC 9V45, and 413 against 603 on a Xeon 8573C.

**What the single job on `main` does.** It builds both sides, so there the order matters. The
`biorouter` tests wait until the `biorouter` library is built, and what uses the library then builds
beside those tests while they are still small. The wait costs about 100 seconds of a job that takes 27
to 30 minutes: five AWS builds compiled in 478 to 507 seconds against 402 before, and four on an EPYC
9V74 in 518 to 699 against 458 and 497. On a Xeon 8573C it cost 46 seconds, and on an EPYC 9V45
nothing. Two other orders were measured and dropped. When what uses the library never built beside the
tests, a build took 662 to 823 seconds. When the library itself was built beside them, a build took 519
to 572 seconds and left as little as 685 MB available.

**Without a cache** the parts hold as well. The `biorouter` tests cannot start before `biorouter-mcp`
and all it needs are built, so by then almost no dependency is left. What still ran beside them was C
code and small crates, in the first 20 seconds and at most 540 MB each, while the tests themselves took
less than 3,000 MB.

What is left to watch is the one large process, because it grows with the crate. When less than
1,000 MB stays available in the `biorouter` part, `--jobs 2` there is the next step: in two builds it needed
13,540 and 13,662 MB and no swap, and compiled in 327 and 329 seconds. After that the crate's tests
have to be divided. The integration shards need far less: at least 5,600 MB stayed available in every
one measured. The macOS and Windows jobs were not measured, and none was lost in the 124 runs from
2026-12-14 to 2026-12-26.

**How the integration shards are dealt.** `scripts/ci/deal-integration-shards.py` holds the
recorded seconds of 31 binaries: the 29 slowest of run 51072592747, and `acp_told_to_end` and
`cut_off_turn_daemon`, which came later, from run 51334695980. It takes the slowest first and
gives each to the shard with the least work so far, counting what each shard spends on its other
steps: 360 seconds in shard 1 (bin targets, Ollama, sandbox), 370 in shard 2 and 455 in shard 3 (both
compile the workspace in the offline step, and shard 3 then builds and drives the served
interface). A binary that is not in the table costs a default, so a new one runs from the day it
lands. Give it a line once it takes over 10 seconds, with the seconds from a hosted log. On `main` one
job runs every binary. `scripts/ci/test-deal-integration-shards.py`, in `guards`, checks that the
shards together hold every binary once and that no line names a binary that is gone.

Until 2026-12-21 the binaries were dealt by name in turn. In run 50944550290 the 338 binaries
ran for 12.1, 11.8 and 5.0 minutes in the three shards, and the shards' work took 20.4, 20.4 and
14.2 minutes, bin targets and compile included. In run 51072592747, the first dealt by weight, the
338 binaries ran for 4.6, 6.1 and 4.6 minutes and the shards' work took 13.2, 16.7 and 16.1. Six of
the weights were estimates then and others came from slower builds, so they were replaced with that
run's seconds. The same binaries dealt again would run for 5.5, 5.2 and 4.6 minutes, which at that
run's compile times makes about 14.1, 15.8 and 16.1 minutes of work.

**What the first run took.** `Rust` run 51072592747 is the first with the layout of 2026-12-22.

| Job | Estimated (min) | Took (min) | Where the time went |
|---|---|---|---|
| `lib tests (ubuntu, biorouter)` | 14.3 to 15.7 | 14.2 | build 9.7, tests 3.1; it failed one test |
| `lib tests (ubuntu, others)` | 13.1 to 14.5 | **17.9** | build 12.2, tests 4.2 |
| `integration (ubuntu, 1/3)` | 16.3 | 14.9 | bin targets 6.3, offline build 2.1, offline tests 4.6 |
| `integration (ubuntu, 2/3)` | 16.3 | **18.0** | build 10.5, tests 6.1 |
| `integration (ubuntu, 3/3)` | 16.3 | **18.3** | build 8.8, tests 4.6, the API contract and the served interface 2.4 |
| `cross-check (x86_64-pc-windows-gnu)` | 11 to 12 | **12.7** | Clippy 11.2 |
| `test (windows-latest)`, subset | about 13.5 (12.5 to 15) | not measured | the run took the full suite |
| **the last required check of an ordinary pull request**, without queue waits | about 17 | **18.6** | `Changed paths`, shard 3, the gate |

An ordinary pull request is one that gets the subset on both macOS and Windows. This one did not: it
changes `.cargo/config.toml`, so both full suites ran, and the full macOS suite ended last, 79.3
minutes after the start, 7.0 of them its wait for a Mac. The same holds for the `ci:full` label, so
the two gates it adds to the library jobs do not hold a pull request up. Of the checks an ordinary
pull request has, the Ubuntu gate came last, 21.4 minutes after the start. The jobs in front of it
had waited up to 2.8 minutes for a runner. With no waits it would have come after 18.6: `Changed
paths` 0.2, shard 3 18.3 and the gate 0.1. The Windows subset should end before that, but its 13.5
is still an estimate. The Vitest gate came after 17.8 minutes (`Frontend` run 51072592667). Before
the changes the last `Rust` job of an ordinary pull request ended after 21.8 minutes without waits,
the median of 26 runs, 2026-12-13 to 2026-12-22 (18.5 to 24.4).

The four jobs in bold were slower than estimated, for two reasons the logs show:

- **Part of the cache did not fit.** The five Ubuntu test jobs found `main`'s cache, 1.9 GB, but
  this branch changes how some dependencies are compiled, so each job compiled 212 to 216 crates,
  where job 157466614567 compiled 70 for its tests. The `biorouter` crate then started 159 and 230
  seconds into the two library builds, against 101. This should end when `main` saves its next
  cache. Only the Windows suite found no cache at all, and it compiled 912 crates. The two Windows
  GNU containers never have one.
- **Hosted runners differ in speed.** The two library jobs ran the same build in 582 and 734 seconds.

The five Ubuntu test jobs used 83.3 runner minutes, against 71.3 for the medians of the four before
them, and the cross check 12.7 against 16.1. Together those six jobs used about 9 more runner
minutes. The socket gate took 11.7 against 10.3, which makes it about 10 for every Ubuntu job that
builds the workspace. What the Windows subset saves is not counted.

A fourth integration shard was left out. In this run `lib tests (ubuntu, others)` ended its work
within half a minute of the longest shard, so shorter shards would have brought the last required
check at most 0.4 minutes sooner, for another build of about 10 minutes and another slot. If later
runs show the library jobs well below the shards, it is worth another look.

**How Vitest is split.** Pull requests, `main` and dispatched runs use the same three shards.
Vitest's own `--shard` gives each runner the same number of files, not the same work: in two runs of
1,620 files the busiest shard's files took 1.48 and 1.54 times the average shard's.
`ui/desktop/vitest.shard.config.mts` deals the longest files first, each to the lightest of the three
shards, and starts them first. The files whose size is far from their time, such as the figure files,
have recorded seconds there, and every other file is estimated from its size and kind. Two of the
figure files, `figures.browser.test.ts` and `plot.browser.test.ts`, share their lists of drawings
with numbered part files (`figuresNoLook1.browser.test.ts` and so on), which `figureParts.test.ts`
holds together: every drawing belongs to exactly one part. `vitestIsolation.test.ts` checks that
every file belongs to one shard and that every event starts all three. The `Static checks` job runs
this file too, so losing the shard that holds it cannot hide the loss. A local run uses the ordinary
configuration.

In `Frontend` run 51072592667, the first dealt this way, the three shards took 16.5, 13.0 and 17.1
minutes. The second had the faster runner: loading files, which is much the same work in every shard,
took it 233 seconds, against 338 and 352. So the recorded seconds stayed then.

**Why `main` is split too.** Until 2026-12-25 `main` ran every file in one job. It took 23 to 34
minutes, and 27.5 on 2026-12-17 (run 49943406329). The next three runs on `main` were cancelled at the
40 minute limit and gave no result. Nothing in them stood still: the three workers were busy to the
end. On 2026-12-25 (run 51854232603) 1,640 of 1,645 files had passed.

- **New files are the cause.** There were 1,468 files on 2026-12-17 and 1,645 on 2026-12-25. The new
  ones took 2,270 of the 5,823 seconds of tests in run 51826989241, most of it in a real browser.
  The files both runs share took 3,123 seconds before and 3,553 after, which runners of different
  speed explain.
- **The order made it worse.** The ordinary configuration starts small files last, and the figure
  part files are a few lines long and take 60 to 120 seconds each. Eight of them started last, when
  every other file was done.

The whole suite needed an estimated 43 minutes in one job. The three shards of run 51826989241 took
13.4, 19.7 and 14.3 minutes. In four pull request runs of 2026-12-25 each shard was the slowest at
least once, because one runner can be 1.4 times as fast as another. With the seconds recorded that
day the tests of the three shards add up to 30, 30 and 31 minutes for one worker at one speed,
against 26, 30 and 34 with the older ones. Each runner has three workers and also loads the files, so
a shard should take about 12 to 19 minutes. That is an estimate until the first run. If a shard comes
near 30 minutes, add a fourth.

**Rust setup.** The Ubuntu library and integration jobs and the macOS and Windows test jobs
retry a failed `protoc` installation once unless cancelled. If the installer fails again,
the job fails. The retry covers only the installer.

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

A change that cannot be read (no base commit, or a file git cannot show) takes the full suite.

macOS gets no dependency rule because everyone who works on this repository builds and tests on a
Mac before pushing, so macOS code is compiled and run on every change; Windows code is not, which
is why Windows keeps the wider rule. Replayed against the open pull requests on 2026-11-13, the
dictation engine pull requests went to both full suites, the Crew coding parity pull request to
the full Windows suite (a Windows `cfg` in its change to `crew/authentication.rs`), and the
interface, test-fix and cost pull requests to the subsets.

**The transfer test on Windows.** "Transfer coordinator publication on Windows" builds the whole
`biorouter` library's tests to run one of them: 6.0 to 10.7 minutes in nine runs between 2026-12-13
and 2026-12-17, about half of the subset job. It proves that a transfer published through a retained
Windows handle is the file that was written, and it runs on every pull request that gets the subset.
The full suite runs it with every other library test.

Since 2026-12-22 the subset builds this test and the Copilot hostname test in one step, "Build the
transfer and hostname tests once". Built apart, one with `-p biorouter` and one with `--workspace`,
they resolved different features, so `biorouter`, `biorouter-mcp`, `biorouter-dictation` and
`biorouter-crew` were compiled twice. Unit graphs for `x86_64-pc-windows-msvc` show that the shared
step builds each once and leaves the two tests' own steps nothing to compile. The second build took
4.6 minutes at the median of the 26 runs in "What the first run took", and 2 to 4 of them should go.
That is an estimate, because the first run took the full suite. On a Mac at four build jobs the
shared build saved between two fifths of the second build and all of it in four tries, three
quarters at the median. If the shared step fails, each test's own step builds what it needs and
reports for itself. The full suite builds the hostname test with `--workspace`, as before, because
its other steps have already built that.

Choosing it by the paths a change touches was tried on 2026-12-21 and taken back the next day. The
test also runs through the session store and the extension manager, so a list of paths would let a
change break it on Windows and show that only on `main`. `scripts/ci/test-choose-os-suite.sh`, in
`guards`, holds the step to every subset run, and replays each rule of the chooser in a throwaway
repository.

### How the tests avoid repeated work

The changes of 2026-12-21 removed no test. A slow test does less work for the same proof, or waits for
a condition instead of a fixed time.

Tests reuse read-only inputs within a process. The settings and mode checks reuse their
checkout scans. Workflow checks keep just paths and flags for the calls they found.
The privacy wiring tests share one source tree. The environment audit checks lines containing
a watched key and preserves the original line numbers.

Settings search tests reuse identical queries only when the tool list is empty. The Crew
manual suite in `Static checks` reuses its fixed comparison result. Each edited fixture
and the final check of the files on disk still run independently.

A test that only needs some speech uses the first 2 seconds of the `jfk.wav` fixture, and the
dictation tests of one binary start one engine at a time, because whisper.cpp's threads spin and
several engines on a small runner cost far more than their sum. The whole clip is still decoded
in each suite that is about a whole recording.

The field rule's tests (`src/browser/agent/protectedField.test.ts`) open one rule per case in one
document, and since 2026-12-25 a case stops its rule from watching when it ends. Before, over a
thousand finished rules went on reading the page of every later case. The file's 2,384 tests took 138
to 207 seconds on a hosted runner. On an Apple Silicon Mac they went from 49 seconds to 11.

One browser `expect.poll` waits up to 10 seconds (`POLL_TIMEOUT_MS` in
`ui/desktop/src/test/timeouts.ts`), where Vitest's default is 1. A poll ends as soon as its check
passes, so the limit costs time only in a run that fails. It does not mend a test that asks too
early: the figure tests ask for a picture once the figure is drawn, not after a fixed 50 ms,
because a page asked before its first drawing never answers.

`.cargo/config.toml` compiles the JavaScript interpreter that draws figures at `opt-level = 1` in
the test profile. Unoptimised, `vega_dry_run` and `plot_cases` were the slowest binaries after the
dictation CLI's, at 213 to 274 and 140 to 214 seconds on the hosted runner. In run 51072592747 they
took 37 and 33. On an Apple Silicon Mac the two then used 87 seconds of processor time instead of
417, and 61 instead of 227. Debug assertions stay on, and `cargo build` is unchanged. Compiling the
interpreter that way takes about 64 seconds more processor time on the same Mac, spent only when the
cache is missed. A cold full macOS job needs about 123 of its 150 minutes, so the limit stays.

Since 2026-12-22 the same file does this for the regex engine (`regex-automata`, `regex-syntax`,
`aho-corasick`, `memchr`) and for the vault's key derivation (`argon2`, `blake2`). The settings
census tests wait on one regex scan of the source tree, which held all four test threads for 30 to
38 seconds, and the vault tests spend their time in `argon2`. On an Apple Silicon Mac at four test
threads the library tests of `biorouter` then used 410 seconds of processor time instead of 490, and
those of `biorouter-mcp` 122 instead of 178. On the hosted runner the tests of `biorouter` took 184
seconds in run 51072592747, against 361 in run 51004841283. The cost is on a developer's own
machine: `cargo build` and `cargo test` keep separate copies of 186 external crate targets, where
the interpreter alone made it 94. CI's test jobs build with `cargo test`, so they gain no second
copy.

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
| `cross-check`, `No inheritable sockets`, the two `lib tests` jobs, the three `integration` shards | skipped |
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
  environment, and the ubuntu socket gate and host clippy steps read
  `env.CI_FULL_SUITE`, so without it the `ci:full` label is ignored with no error. That `website-only.sh` itself reads it is held by its self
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

Rust runs every library's tests in `lib tests (ubuntu, all)` and the integration binaries
together in `integration (ubuntu, 1/1)`. The nightly
schedule skips `guards`, `cross-check` and the separate Windows socket job. Frontend runs
on pushes to `main` and manual dispatches with the jobs a pull request gets, the three Vitest
shards included. Only pull requests run `Changed paths`.

| Job or step | Why it is not on a pull request |
|---|---|
| full `test (macos-latest)`: lib + bins, Ollama readiness, "Backends declare macOS 12.0", the dictation engine, worker role and supervisor tests (Metal), the first-request budget binaries (their macOS ceilings) | 58 min median on the scarcest runner; see the subset rule above. Also on a pull request labelled `ci:full` |
| full `test (windows-latest)`: lib + bins (with `--timings`), Ollama readiness, the dictation engine, worker role and supervisor tests (the MSVC engine build, M-3), the first-request budget binaries (their Windows ceilings) | 33 min median. Also on `ci:full` |
| MSVC hostname clippy gate (in the full `test (windows-latest)`) | 3.2 to 9.2 min; the same rule is held on every pull request on windows-gnu. It is part of the full suite, so it also runs with `ci:full` and on a pull request whose change selects that suite |
| `cross-check (x86_64-unknown-linux-gnu)` (push and dispatch) | compiles what the ubuntu jobs already compile, in the release's bullseye image; the nightly full cross build covers that image too |
| ubuntu leg of the socket gate (in `lib tests (ubuntu, all)`) | 4.7 min; the gate guards a Windows property, and the Windows leg runs on every pull request. Also on `ci:full`, in `lib tests (ubuntu, biorouter)` |
| host `cargo clippy --workspace --all-targets` (in `lib tests (ubuntu, all)`) | 7.5 min; most of its lints only warn. It fails on a compile error, which the cross check and the test builds catch on every pull request, and on Clippy's `correctness` lints, which are errors by default. The windows-gnu pass denies those too, but it does not compile code that is left out on Windows, such as `cfg(unix)`. No other job checks them there, so without `ci:full` such a lint shows first on `main`. Also on `ci:full`, in `lib tests (ubuntu, others)` |
| `cross-build-nightly` (nightly and dispatch) | the full release build of both cross targets, the glibc floor, the runtime-library contract, the dictation self test on bullseye, the old-processor check (DD-12), Windows system DLLs only, capture absent from the daemon (P-10); then `windows-native-dictation` runs the mingw binaries on real Windows under a folder name that is not ASCII (M-1) |

**Windows GNU.** `scripts/ci/check-windows-gnu.sh` compiles every target, tests included, in one
`cargo clippy --workspace --all-targets`. Until 2026-12-22 it ran `cargo check` and then a hostname
Clippy over the libraries and binaries, which checked the workspace twice: 648 seconds of processor
time on a Mac, against 451 for the one pass. In run 51072592747 the one pass took 11.2 of the job's
12.7 minutes. The pass denies `clippy::disallowed_methods`, now in test code as well, and
`clippy::correctness`, which Clippy denies by itself and the old command therefore held. It silences
the rest of Clippy, which only warns. `--keep-going` checks the other crates after one fails.

The one pass does not compile every line that ships. Building the tests turns on the features that
the dev-dependencies ask for, so a branch such as `cfg(not(feature = "test-support"))` is left out.
There were four on 2026-12-22, in `safe_fetch.rs`, `computer_use/support.rs` and
`privacy/system_auth.rs`, and the old hostname command compiled them. The socket gate, a job of its
own, compiles the libraries and binaries with the features that ship, for the same target and on
every pull request. So `sys_info::hostname` is in its list as well
(`scripts/clippy-non-inheritable/clippy.toml`), and it denies `clippy::correctness` too. A hostname
call in one of those branches fails that job, not the cross check.
`scripts/ci/test-check-windows-gnu.py`, in `guards`, holds the entry in both lists and the command
and condition of both jobs.

**Full macOS suite, measured first.** The library and binary step is most of this job (65.9 of
87.5 minutes on 2026-12-22, and 52.3 of 71.8 in run 51072592747 the same day), and the hosted Mac has
3 cores and 7 GB of memory. To tell whether that step is short of processor or of memory, its log
gives more since 2026-12-21, and it builds and tests as before. Cargo's `Finished` line marks the end
of compilation. The `macos-cargo-timings` artifact holds each crate's build time. `sysctl
vm.swapusage` before and after shows the swap in use. `/usr/bin/time -l` gives the elapsed time and
the largest single process, not the memory of all of them together.

Run 51072592747 is the first to say. The build took 38.1 minutes and the tests about 14. The step used
4,823 seconds of processor time in 3,140 seconds, about half of the three cores, and 1,308 of those
were the system's own. The largest process held 3.2 GB. No swap was in use before and 162 MB after.
So the step did run into swap, but a little, and idle cores are also what a build with long stretches
of one large crate leaves. It does not settle the question. Two build jobs instead of three
(`--jobs 2`) stays a trial to dispatch, not a default: it can help only if the step swaps, and it also
leaves one crate's code generation two threads instead of three, which is slower when memory is not
the limit.

Check `main` after merging for failures that the macOS or Windows subset could have missed.

To get the full suites on a pull request, add the `ci:full` label and push again. GitHub reads a
pull request's labels from the event that started the run, so re-running an old run does not pick
the label up. Dispatching the `Rust` workflow on a branch runs everything, the Linux cross check and
the nightly's full cross build included, which the label does not bring.

**Nothing runs on fewer pull requests than before 2026-12-21.** What a pull request leaves out without
`ci:full` is what the table above lists, as it was then.

A pull request that changes what a chat's first request carries (the system prompt, a
capability's instructions, a tool description or what a roster offers) moves the first-request
ceilings, kept per OS family. The ubuntu shards run the four budget binaries like any other
integration binary and check the Linux sections on every pull request; the step "cargo test
(first-request budget)" in the macOS and Windows test jobs in `rust.yml` runs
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
`Changed paths`, `guards`, both cross jobs, every library job and every integration job passed;
`Unit tests (vitest)` fails unless every vitest job, `Static checks` (which carries the
registry generator checks) and, since 2026-12-21, `Jupyter AI package` passed. Before, only the test jobs themselves were required, so a pull request with a
red retired-name guard, a red cross check or a type error could merge as soon as auto-merge saw
the five required names green. A gate uses `if: ${{ !cancelled() }}`, not `always()`, so a
cancelled run does not leave it queued holding a concurrency group, and it counts as passing a
job that a `schedule` run skips by design, and every Rust job a website only pull request skips
(see "A change to the website only").

`BAAM shelf (browser)`, `Preview panel and dictation capture (Electron)` and
`Console windows (Windows)` are informational and stay outside the gate.

## Runner slots

The organisation's plan runs at most 20 jobs at once across all its workflows, 5 of them on macOS,
and a job that finds no free slot waits in the queue. The first run of this layout (#498's own,
2026-11-13 23:18 to 23:48 UTC) found the repository at exactly 20 running jobs in every
two-minute sample for its first 20 minutes, most of them belonging to `main`-branch runs still on
the old layout; its ubuntu jobs waited 9 to 17 minutes to start. So past a point, splitting a run
into more jobs makes it slower, not faster, and the cheapest minutes to win are slots:

- Only pull requests split the Ubuntu library tests into two jobs and the Ubuntu integration tests
  into three shards. Vitest was the same until 2026-12-25. Its three shards use about the same runner
  minutes as the one job on `main` did, and hold each slot for less than half as long.
- The registry generator checks run inside `Static checks` rather than in a job of their own.
- `no-ai-coauthor` runs on pull requests and on pushes to `main`, not also on every push to a
  pull request's branch, where it answered the same question twice.
- A newer push to `main` cancels the older `main` run (below).
- A newer push to a pull request cancels that pull request's older run in every workflow but the
  short `no-ai-coauthor`. `Biorouter Copilot native payloads` joined them on 2026-12-21, and its
  run holds two Macs, three container builds and the fixture jobs. A dispatched payload run is a
  release gate and is never cancelled.
- The two Electron checks share one macOS job, because only 5 of the 20 slots are Macs.

A pull request running both workflows in full has 21 jobs across Rust and Frontend
(12 and 9). A push to `main` that runs both has 18 (9 and 9). The gates wait for their
dependencies, so fewer jobs can run at once: 18 of a pull request's 21, and 19 with the short
`no-ai-coauthor`.

Those 19 are Rust, Frontend and `no-ai-coauthor` alone. The workflows that start by path add their own
jobs: `Apps smoke` one, `Rebuilt session storage acceptance` one, `Dictation accuracy` one at a time,
and `Biorouter Copilot native payloads` up to six at once. So one pull request can fill the 20 slots:
a change to both `crates/biorouter-mcp/` and `crates/biorouter-server/` can ask for all of them, and
one that also starts the Copilot payloads asks for more, and then its own jobs wait for each other.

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

- `v0-rust-ubuntu-latest-test-…`: written by `lib tests (ubuntu, all)` on `main`, read by it and by
  a pull request's two library jobs and three shards (`shared-key: ubuntu-latest-test`). The key is
  the one the old `test` job wrote, so the switch needed no cold start. The key also covers every
  `CARGO_*` and `RUST*` variable of the job, so the two that name the library jobs' scripts are set in
  the test step alone, and `test-run-lib-part.py` holds that.
- `v0-rust-macos-latest-test-…` and `v0-rust-windows-latest-test-…`: the same keys as before,
  written by the full suites on `main`.
- The `serve` (2.0 GB) and `openapi-contract` (1.3 GB) entries are no longer written; GitHub
  drops them after a week unread, which leaves room under the ceiling.
- The cross-check jobs carry no cache. Theirs never survived to be read.
- `security-storage.yml` still asks for the old `serve` key, so it restores nothing. It must not
  read `ubuntu-latest-test`: its runner and its runtime image are Ubuntu 24.04, that cache is
  written on a newer Ubuntu, and the key does not hold the release, so it would restore build
  scripts and C++ objects made against a newer glibc.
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
| hostname clippy gate on MSVC, every pull request | windows-gnu on every pull request, in the cross check and the socket gate; MSVC in every full Windows suite |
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
- A new ubuntu test job reads the shared cache with `save-if: "false"`; only `lib-tests` on `main`
  writes it, so five jobs never race to write one key. Keep `cargo test --workspace`, never `-p` or
  `--exclude`, or the job rebuilds the dependencies it should have restored. That holds for the two
  library jobs as well, which divide the work with a compiler wrapper and not by package (109 and 9
  crates rebuilt otherwise).
- A step that builds the `biorouter` library's tests beside the crates that use it needs more memory
  than a hosted ubuntu runner has. Put it behind `scripts/ci/build-lib-part.sh`, and measure what it
  needs first.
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
