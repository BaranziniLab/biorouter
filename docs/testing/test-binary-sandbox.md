# Test binaries run in a throwaway app folder

> **What this is.** The rule that every Rust test binary in this workspace runs with its own temporary `BIOROUTER_PATH_ROOT` and an in-memory credential store, which code gives each binary those two things, the checks that hold a new test file to the rule, and how to add one.
> **Status:** Current. Every `biorouter` and `biorouter-acp` test binary since `48fcc9c95` (2026-12-18); the `biorouter`, `biorouter-cli` and `biorouter-server` sandboxes are older.
> **Audience:** developers who add or run Rust tests, and agents that run `cargo test` on a computer where a person keeps their own Biorouter folders.

A test binary resolves paths the way the shipped app does. With no `BIOROUTER_PATH_ROOT` in force, `Config::global()` writes the developer's own `config.yaml`, the first agent seeds the built-in skills and the Soul knowledge base into their config folder, and request logs land in their state folder. On 2026-12-18 one run of `crates/biorouter/tests/subagent_delegation.rs`, which set no root, rewrote four built-in skills and the Soul graph cache in a developer's own `~/.config/biorouter`. So every test binary now sets its root before `main`, and no test file has to remember to. You need neither `BIOROUTER_PATH_ROOT` nor `BIOROUTER_DISABLE_KEYRING` to run `cargo test` safely.

## What every test binary gets

Two things, each from a `#[ctor]` constructor that runs before `main`, before the test harness starts any thread:

- An in-memory credential store in place of the macOS Keychain, the Windows Credential Manager or the Linux Secret Service (`keep_this_test_binary_off_the_os_credential_store!`, `crates/biorouter/src/config/test_binary_credentials.rs:155`). [Secret storage](../security/secret-storage.md#tests-never-use-the-credential-store) says why.
- `BIOROUTER_PATH_ROOT` pointed at a new temporary folder, unless a root is already in force (`keep_off_the_real_app_folder`, `crates/biorouter-mcp/src/test_binary_root.rs:36`). Every store then resolves under `<root>/config`, `<root>/data`, `<root>/state` and `<root>/cache`; see [the folders that follow the root](../configuration/environment-variables.md#development-and-testing).

Each binary also carries a test that fails when it did not get them: `this_test_binary_never_reaches_the_os_credential_store` (`test_binary_credentials.rs:163`) and `this_test_binary_runs_in_a_throwaway_app_folder` (`test_binary_credentials.rs:204`), or the checks of its crate's own sandbox.

## Where each binary gets them

| Test binary | What sets the root | What installs the credential store |
| --- | --- | --- |
| every `tests/*.rs` of `biorouter` and `biorouter-acp` | `biorouter::sandbox_this_test_binary!()` near the top of the file (`test_binary_credentials.rs:194`) | the same macro |
| the `biorouter-acp` and `biorouter-bench` library test binaries | the same macro under `#[cfg(test)]` in `lib.rs` (`crates/biorouter-acp/src/lib.rs:13`, `crates/biorouter-bench/src/lib.rs:14`) | the same macro |
| the `biorouter` library test binary | the constructor in `crates/biorouter/src/test_sandbox.rs:103` | the credential macro in the same file (`:34`) |
| the `biorouter-cli` library test binary and every `tests/*.rs` of the CLI | the constructor in `crates/biorouter-cli/src/test_sandbox.rs:114`, which each test file declares as `mod test_sandbox;` | the credential macro in the same file (`:98`) |
| the `biorouter-server` library test binary, `biorouterd`'s and every `tests/*.rs` of the server | the constructor in `crates/biorouter-server/src/test_sandbox.rs:135`, declared the same way | the credential macro in the same file (`:126`) |
| the `biorouter-mcp` library test binary | the constructor in `crates/biorouter-mcp/src/test_sandbox.rs:19` | none needed: `biorouter-mcp` has no `keyring` dependency |
| every `tests/*.rs` of `biorouter-mcp` | `crates/biorouter-mcp/tests/support/path_sandbox.rs:15`, which each file includes with `#[path]` | none needed |

The macro and the two `biorouter-mcp` sandboxes take their root from one function, `biorouter_mcp::test_binary_root::keep_off_the_real_app_folder`. The `biorouter`, `biorouter-cli` and `biorouter-server` sandboxes make their own root and do more with it: they freeze the process-wide stores at that root, so a test that later moves `BIOROUTER_PATH_ROOT` under a `TempDir` of its own cannot pin a store inside a folder about to be deleted, and they set `BIOROUTER_DISABLE_KEYRING=true` for the processes their tests start. [Process-global state](process-global-state.md) explains the freezing. The macro does neither.

## How the root behaves

- **An outer root wins.** Export `BIOROUTER_PATH_ROOT` before `cargo test` to choose the folder yourself. A binary that sets a root of its own, in its own constructor or under `env_lock` inside a test, still does; the temporary folder is only the default underneath it. Unset, blank and not UTF-8 all count as no root, the rule every resolver uses (`path_root_override`, `crates/biorouter-mcp/src/paths.rs:48`), so a blank value cannot pass for a sandbox while the resolvers read the real folders.
- **No folder, no run.** If no temporary folder can be made, the binary prints why and aborts before `main` (`test_binary_root.rs:38`) rather than run against the real folders. A panic cannot unwind out of a constructor, so it is an abort.
- **The folder stays.** It is not removed when the binary exits (`root.keep()`, `test_binary_root.rs:39`), because anything in the process may resolve into it until then. Each run leaves one folder per test binary in the temporary directory.
- **A child inherits the root, not the keyring setting.** The variable is set before `main`, so a process a test starts inherits it unless the test clears the child's environment. The macro does not set `BIOROUTER_DISABLE_KEYRING`, so a test that starts a real `biorouter` or `biorouterd` passes that variable on the child's command itself.
- **Constructors run in link order**, which changes from build to build. A binary whose own constructor clears the environment must keep `BIOROUTER_PATH_ROOT` and `TMPDIR`, as `isolate_this_process` does (`crates/biorouter/tests/budget_support/mod.rs:850`), so the root is the same whichever constructor runs first.

## The census and the guard

`every_test_binary_that_links_biorouter_keeps_off_the_os_credential_store` (`test_binary_credentials.rs:454`) reads every crate that links `biorouter` and fails, naming the file, when:

- a `tests/*.rs` neither has a line that starts with `biorouter::sandbox_this_test_binary!` nor declares `mod test_sandbox;` in a crate whose `src/test_sandbox.rs` invokes the credential macro;
- a library root, or a binary root that declares modules or tests, neither declares its crate's `test_sandbox` nor invokes `sandbox_this_test_binary!` under `#[cfg(test)]`;
- `sandbox_this_test_binary!` appears in a `test_sandbox.rs`, or in a file that declares one. Those sandboxes make, freeze and check their own root, so a second constructor racing to make one would leave link order to decide which root the binary gets.

The credential macro alone in a `tests/*.rs` fails the census: it keeps the Keychain out and leaves the app folder where it was. The census also fails when it checked 150 binaries or fewer, so a census that stops looking cannot pass.

`only_test_code_keeps_a_binary_off_the_os_credential_store` (`test_binary_credentials.rs:547`) fails when anything under a crate's `src/` invokes either macro, or calls `keep_off_the_real_app_folder`, outside a `#[cfg(test)]` item or a `test_sandbox.rs`. No environment variable and no Cargo feature turns either on, so a shipped binary, and the development `biorouterd` the desktop app runs, use the person's own folders and credential store.

`biorouter-mcp` does not link `biorouter`, so it has checks of its own: `every_integration_binary_is_sandboxed` (`crates/biorouter-mcp/tests/support/path_sandbox.rs:24`) fails when a file in its `tests/` does not include the sandbox, and `this_binary_never_reaches_the_real_app_folder` (`crates/biorouter-mcp/src/test_sandbox.rs:122`) fails when its library test binary had no root before `main`.

## Adding a test file

In a new `tests/*.rs` of `biorouter` or `biorouter-acp`, put this line near the top, at module level:

```rust
biorouter::sandbox_this_test_binary!();
```

In `biorouter-cli` or `biorouter-server`, declare the crate's sandbox instead, and never add the macro beside it:

```rust
#[path = "../src/test_sandbox.rs"]
mod test_sandbox;
```

In `biorouter-mcp`, include the integration sandbox:

```rust
#[path = "support/path_sandbox.rs"]
mod path_sandbox;
```

A new crate that links `biorouter` and has no `test_sandbox.rs` invokes the macro in its `lib.rs` under `#[cfg(test)]`, as `biorouter-bench` does, and needs `ctor` among its dev-dependencies. Then run the census:

```bash
cargo test -p biorouter --lib config::test_binary_credentials
```

## What was measured

On 2026-12-18, with `HOME` and `TMPDIR` pointed at empty folders, each binary below was run before and after the change (`48fcc9c95`), and the entries it wrote under `HOME` were counted:

| Test binary | Before | After |
| --- | --- | --- |
| `biorouter`'s `subagent_delegation` | 95 | 0 |
| `biorouter`'s `steer_always_lands` | 4 | 0 |
| `biorouter`'s `turn_abort_tests` | 3 | 0 |
| `biorouter-acp`'s `server_test` | 19 | 0 |

Before the change the census listed 153 test binaries without a root. With `TMPDIR` pointing at a folder that does not exist, a binary aborts before `main` and writes nothing.

## Related documentation

- [Secret storage](../security/secret-storage.md#tests-never-use-the-credential-store): why the credential store is replaced, and how a test that starts a real binary keeps that binary off it too.
- [Environment variables](../configuration/environment-variables.md#development-and-testing): `BIOROUTER_PATH_ROOT` and the folders that follow it.
- [Process-global state in the Rust workspace](process-global-state.md): why the `biorouter`, CLI and server sandboxes freeze their stores, and the tests that move the root under `env_lock`.
