# Testing

How this repository's tests are kept honest: what a test may safely touch, which shared state
it must not inherit, and the standing guards that stop a fixed hazard from quietly coming back.

Come here when a test fails in a subsystem your change never touched, when you are about to
write to the process environment from a test, or when you are adding a source-scan guard. This
folder is about the *properties* tests must hold. How to run a particular suite lives with the
subsystem it exercises, and the crate-level commands are in
[`CLAUDE.md`](../../CLAUDE.md).

| Document | What it covers |
|---|---|
| [Biorouter Copilot fixture acceptance](copilot-fixture-acceptance.md) | How Biorouter Copilot is driven against real fixture apps through its own tools on Linux, Windows and macOS, drag and drop included, how to reproduce the Linux drive in Docker, and what has been measured. |
| [The first-request budget](first-request-budget.md) | The tests that count the first request each roster sends to its model, block by block and tool by tool; why the comparison is equality; the ceilings per OS family; how to change a ceiling; and why a pull request that moves one needs `ci:full`. |
| [Continuous integration: what runs when](continuous-integration.md) | Which GitHub Actions checks run on a pull request, after a merge to `main`, nightly and on a release; the measured cost of each job; why macOS and Windows run a subset on a pull request and what sends one to the full suite; the gate jobs behind the required check names; and where every check that left the pull request set runs now. |
| [Test binaries run in a throwaway app folder](test-binary-sandbox.md) | Why every Rust test binary runs with its own temporary `BIOROUTER_PATH_ROOT` and an in-memory credential store, which code gives each binary those, the census and guard that hold a new test file to it, and the one line a new test file needs. |
| [Process-global state in the Rust workspace](process-global-state.md) | The audit of every process-global value the crates read and write — environment variables, `Paths::*`, statics frozen at first read, mutable registries — plus the ledger of unlocked readers, the two non-interchangeable remedies, and the recipes to re-measure it all. |

## Related documentation

- [How this documentation is organized](../organization.md) — where a document belongs, and how to add to this folder
- [System overview](../architecture/system-overview.md) — the crate boundaries the audit walks
