//! Whether Biorouter Copilot can work on this computer (E-3): the answer its builtin entry gives
//! as [`crate::Support`], so a model is offered Copilot's tools only where Copilot can work.
//!
//! The checks are the cheap half of setup's own, and setup reads the same functions
//! (`diagnostics()` and `doctor()`), so the two never disagree. In order:
//! 1. the runtime payload, on every OS and before anything else is asked (no hash pass);
//! 2. on Linux, a desktop session (a session bus and a display), then at-spi2-core
//!    [`super::ATSPI_MINIMUM`] or newer;
//! 3. on macOS, the person's grants (Accessibility and Screen Recording), read through setup's own
//!    readiness answer ([`super::probe_readiness`]). Windows needs no grant.
//!
//! 1 and 2 are decided once per process. 3 is read again every time a tool list is built, from the
//! answer setup keeps for 30 seconds and renews when the person uses Check again or Request access,
//! so a person who allows Copilot gets its tools in their next new chat without restarting
//! Biorouter.
//!
//! Where Copilot cannot work its section is dropped and its calls are refused with the reason.
//! Where only the grants are missing its section keeps one sentence, [`NOT_ALLOWED_YET`], which a
//! call is refused with too. Offering is not a security decision: consent, the readiness check at
//! call time and the AD-12 guard still decide every call. So an answer that could not be read in
//! time offers the tools.

use super::contract::Platform;
use crate::Support;
use futures::future::BoxFuture;
use serde_json::Value;
use std::sync::OnceLock;
use std::time::Duration;

/// The one sentence a chat keeps when Copilot is installed and the operating system has not let it
/// in yet, and the refusal a call gets meanwhile.
pub const NOT_ALLOWED_YET: &str = "Biorouter Copilot is installed but not yet allowed on this \
computer; the person turns it on in Settings, under Biorouter Copilot: Check setup, then Request \
access.";

const MISSING_RUNTIME: &str = "Biorouter Copilot cannot work on this computer: its runtime is not \
installed with this copy of Biorouter.";
const INCOMPATIBLE_RUNTIME: &str = "Biorouter Copilot cannot work on this computer: its \
runtime does not match this copy of Biorouter.";
const NO_DESKTOP: &str = "Biorouter Copilot cannot work on this computer: no graphical desktop \
session is reachable from Biorouter's backend.";
const OLD_ATSPI: &str = "Biorouter Copilot cannot work on this computer: it needs the \
accessibility bridge at-spi2-core 2.52 or newer, which this computer does not have.";

/// How long a model's tool list waits for one machine read: the at-spi package query, or the
/// grant read on macOS. Past it the tools are offered.
const ROSTER_READ_BOUND: Duration = Duration::from_secs(2);

/// What the runtime probe found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Runtime {
    Present,
    Missing,
    Incompatible,
}

impl Runtime {
    /// How a failed probe reads, for `diagnostics()` and for the tool list alike.
    pub(crate) fn of_error(error: &anyhow::Error) -> Self {
        if error.to_string().contains("incompatible_runtime") {
            Self::Incompatible
        } else {
            Self::Missing
        }
    }

    /// Setup's status word for a failed probe.
    pub(crate) fn status(self) -> &'static str {
        match self {
            Self::Present => "probe_pending",
            Self::Missing => "missing_runtime",
            Self::Incompatible => "incompatible_runtime",
        }
    }
}

/// The at-spi2-core version as the package manager gave it, or why it gave none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AtspiRead {
    Found(String),
    /// No known package manager answered (NixOS, Alpine), or none knew the package.
    NotReadable,
    /// The read outlived its deadline. `doctor()` reads with none, so only a tool list sees this.
    TimedOut,
}

/// What `doctor()` names when the bridge is too old or unknown ("2.50.0", "not readable"), or
/// `None` when it is new enough. A read that timed out is `None`: unknown is offered.
pub(crate) fn atspi_shortfall(read: &AtspiRead) -> Option<String> {
    match read {
        AtspiRead::Found(version) if super::version_at_least(version, super::ATSPI_MINIMUM) => None,
        AtspiRead::Found(version) => Some(version.clone()),
        AtspiRead::NotReadable => Some("not readable".into()),
        AtspiRead::TimedOut => None,
    }
}

/// Whether a Linux desktop session is reachable from this process: a session bus and a display.
pub(crate) fn linux_desktop_reachable() -> bool {
    std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
        && (std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some())
}

/// The machine-wide half: the runtime first, on every OS, then on Linux the desktop and then the
/// bridge. Each probe is asked only when the answer still depends on it.
fn decide_machine(
    platform: Platform,
    runtime: impl FnOnce() -> Runtime,
    desktop: impl FnOnce() -> bool,
    atspi: impl FnOnce() -> AtspiRead,
) -> Support {
    match runtime() {
        Runtime::Present => {}
        Runtime::Missing => return Support::Unsupported(MISSING_RUNTIME),
        Runtime::Incompatible => return Support::Unsupported(INCOMPATIBLE_RUNTIME),
    }
    if matches!(platform, Platform::MacOs | Platform::Windows) {
        return Support::Supported;
    }
    if !desktop() {
        return Support::Unsupported(NO_DESKTOP);
    }
    match atspi_shortfall(&atspi()) {
        Some(_) => Support::Unsupported(OLD_ATSPI),
        None => Support::Supported,
    }
}

/// The person's grants, as setup's readiness answer reports them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grant {
    Allowed,
    NotAllowed,
    /// The answer could not be read, or not in time.
    Unknown,
}

impl Grant {
    /// "Not allowed" only on the engine's own word (`doctor()` counts a state it could not read
    /// as not granted, and says `os_permission_required`).
    fn of_readiness(readiness: &Value) -> Self {
        match readiness.get("status").and_then(Value::as_str) {
            Some("ready") => Self::Allowed,
            Some("os_permission_required") => Self::NotAllowed,
            _ => Self::Unknown,
        }
    }
}

/// The machine-wide answer with the grants on top: only a machine where Copilot can work can be
/// waiting for them.
fn with_grant(machine: Support, grant: Grant) -> Support {
    match (machine, grant) {
        (Support::Supported, Grant::NotAllowed) => Support::NotAllowedYet(NOT_ALLOWED_YET),
        (machine, _) => machine,
    }
}

/// Copilot's [`crate::BuiltinDef::machine_supported`].
pub fn machine_supported() -> BoxFuture<'static, Support> {
    Box::pin(async {
        if let Some(pinned) = test_support::pinned() {
            return pinned;
        }
        let (platform, machine) = this_machine().await;
        if machine != Support::Supported || platform != Platform::MacOs {
            return machine;
        }
        with_grant(machine, grant_now().await)
    })
}

/// This computer's platform and machine-wide answer. A test's stand-in Mac
/// (`test_support::StandInMac`) has its runtime, and nothing on the computer is probed.
async fn this_machine() -> (Platform, Support) {
    if test_support::stood_in() {
        let mac = Platform::MacOs;
        let machine = decide_machine(mac, || Runtime::Present, || true, || AtspiRead::TimedOut);
        return (mac, machine);
    }
    (Platform::current(), machine_wide().await)
}

/// [`decide_machine`] for this process, decided once and logged once.
async fn machine_wide() -> Support {
    static MACHINE: OnceLock<Support> = OnceLock::new();
    if let Some(machine) = MACHINE.get() {
        return *machine;
    }
    // A filesystem probe and, on Linux, a package query: not on an async worker.
    let decided = tokio::task::spawn_blocking(|| {
        *MACHINE.get_or_init(|| {
            let decided = decide_machine(
                Platform::current(),
                || match super::manifest::probe() {
                    Ok(_) => Runtime::Present,
                    Err(error) => Runtime::of_error(&error),
                },
                linux_desktop_reachable,
                || atspi_now(ROSTER_READ_BOUND),
            );
            if let Support::Unsupported(reason) = decided {
                tracing::warn!(
                    reason,
                    "Biorouter Copilot's tools are not offered to models"
                );
            }
            decided
        })
    })
    .await;
    // A decision that panicked offers the tools, as an unknown answer does, and is asked again.
    decided.unwrap_or(Support::Supported)
}

fn atspi_now(deadline: Duration) -> AtspiRead {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        super::linux::atspi_read(Some(deadline))
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        let _ = deadline;
        AtspiRead::NotReadable
    }
}

/// The grants, through setup's own answer. The read runs on its own task, so one that outlives
/// the bound still renews setup's answer for the next tool list.
async fn grant_now() -> Grant {
    let read = tokio::spawn(super::probe_readiness(false));
    match tokio::time::timeout(ROSTER_READ_BOUND, read).await {
        Ok(Ok(readiness)) => Grant::of_readiness(&readiness),
        _ => Grant::Unknown,
    }
}

/// Lets an in-process test pin Copilot's answer, so a roster it measures does not depend on the
/// machine it runs on, or stand in for what the operating system tells Copilot, so a test drives
/// the real path above it ([`StandInMac`]). Compiled only into this crate's tests and into crates
/// whose `[dev-dependencies]` enable `test-support`; no environment variable reaches it, so a
/// subprocess can never be pinned or stood in for.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use crate::Support;
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};

    static PINNED: Mutex<Option<Support>> = Mutex::new(None);
    static STAND_IN: Mutex<Option<StandInMac>> = Mutex::new(None);

    /// Pin the answer for the rest of this process, or `None` to read the machine again.
    pub fn pin(support: Option<Support>) {
        *PINNED.lock().unwrap_or_else(PoisonError::into_inner) = support;
    }

    pub(super) fn pinned() -> Option<Support> {
        *PINNED.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the operating system tells Copilot, stood in for: a Mac with Copilot's runtime
    /// installed, whose permission read reports the person's grants as `granted` holds, and on
    /// which setup's Request access asks the system for nothing. Everything above it is the real
    /// code: the machine-wide decision, the answer setup keeps, a tool list's read of it and
    /// Request access's fresh read. So a test runs the macOS path on every OS and never touches
    /// this computer's desktop, its permissions or the engine.
    #[derive(Clone, Debug, Default)]
    pub struct StandInMac {
        pub granted: Arc<AtomicBool>,
    }

    /// Stand in for this computer for the rest of this process, or `None` to read it again. The
    /// answer setup keeps is forgotten either way, because it was read from the other machine.
    pub fn stand_in(machine: Option<StandInMac>) {
        *STAND_IN.lock().unwrap_or_else(PoisonError::into_inner) = machine;
        super::super::READINESS.forget();
    }

    pub(in crate::computer_use) fn stood_in() -> bool {
        STAND_IN
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// The stand-in's answer where setup reads the engine (`fresh_readiness`), in its shape.
    pub(in crate::computer_use) fn stood_in_readiness() -> Option<Value> {
        let stand_in = STAND_IN.lock().unwrap_or_else(PoisonError::into_inner);
        stand_in.as_ref().map(|mac| {
            let status = if mac.granted.load(Ordering::SeqCst) {
                "ready"
            } else {
                "os_permission_required"
            };
            json!({ "status": status })
        })
    }
}

#[cfg(not(any(test, feature = "test-support")))]
pub(super) mod test_support {
    pub(super) fn pinned() -> Option<crate::Support> {
        None
    }

    pub(in crate::computer_use) fn stood_in() -> bool {
        false
    }

    pub(in crate::computer_use) fn stood_in_readiness() -> Option<serde_json::Value> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn present() -> Runtime {
        Runtime::Present
    }

    fn unasked<T>() -> T {
        panic!("this probe must not be asked once the answer is known")
    }

    fn on_mac(grant: Grant) -> Support {
        with_grant(
            decide_machine(Platform::MacOs, present, unasked, unasked),
            grant,
        )
    }

    fn on_linux(desktop: bool, atspi: AtspiRead) -> Support {
        decide_machine(Platform::LinuxX11, present, || desktop, || atspi)
    }

    #[test]
    fn ready_is_offered() {
        assert_eq!(on_mac(Grant::Allowed), Support::Supported);
    }

    #[test]
    fn missing_os_permission_is_hidden_with_one_note() {
        assert_eq!(
            on_mac(Grant::NotAllowed),
            Support::NotAllowedYet(NOT_ALLOWED_YET)
        );
        // One sentence: a single full stop, at the end, and no line break.
        assert_eq!(NOT_ALLOWED_YET.matches('.').count(), 1, "{NOT_ALLOWED_YET}");
        assert!(NOT_ALLOWED_YET.ends_with('.') && !NOT_ALLOWED_YET.contains('\n'));
        // It says how the person turns it on, in the words setup shows.
        for words in ["Settings", "Check setup", "Request access"] {
            assert!(NOT_ALLOWED_YET.contains(words), "{words}");
        }
    }

    #[test]
    fn an_unreadable_grant_is_offered() {
        assert_eq!(on_mac(Grant::Unknown), Support::Supported);
        for status in ["probe_failed", "probe_pending", "missing_runtime"] {
            assert_eq!(
                Grant::of_readiness(&json!({ "status": status })),
                Grant::Unknown
            );
        }
        assert_eq!(Grant::of_readiness(&json!({})), Grant::Unknown);
    }

    #[test]
    fn missing_runtime_is_hidden() {
        for platform in [Platform::MacOs, Platform::Windows, Platform::LinuxX11] {
            let support = decide_machine(platform, || Runtime::Missing, unasked, unasked);
            assert_eq!(support, Support::Unsupported(MISSING_RUNTIME));
            // A grant cannot bring back a machine that has no runtime.
            assert_eq!(with_grant(support, Grant::Allowed), support);
            assert_eq!(with_grant(support, Grant::NotAllowed), support);
        }
    }

    #[test]
    fn incompatible_runtime_is_hidden() {
        let support = decide_machine(Platform::MacOs, || Runtime::Incompatible, unasked, unasked);
        assert_eq!(support, Support::Unsupported(INCOMPATIBLE_RUNTIME));
        let error = anyhow::anyhow!("computer_use_incompatible_runtime: wrong target");
        assert_eq!(Runtime::of_error(&error), Runtime::Incompatible);
        assert_eq!(Runtime::of_error(&error).status(), "incompatible_runtime");
        let error = anyhow::anyhow!("computer_use_missing_runtime: no payload");
        assert_eq!(Runtime::of_error(&error).status(), "missing_runtime");
    }

    #[test]
    fn a_failed_probe_hides_before_any_linux_check() {
        // The Linux probes panic if asked: a failed runtime probe answers first.
        let support = decide_machine(
            Platform::LinuxWayland,
            || Runtime::Missing,
            unasked,
            unasked,
        );
        assert_eq!(support, Support::Unsupported(MISSING_RUNTIME));
    }

    #[test]
    fn linux_without_a_desktop_is_hidden() {
        let support = decide_machine(Platform::LinuxX11, present, || false, unasked);
        assert_eq!(support, Support::Unsupported(NO_DESKTOP));
    }

    #[test]
    fn linux_old_atspi_is_hidden() {
        assert_eq!(
            on_linux(true, AtspiRead::Found("2.50.0".into())),
            Support::Unsupported(OLD_ATSPI)
        );
        assert_eq!(
            on_linux(true, AtspiRead::Found("2.52.0".into())),
            Support::Supported
        );
    }

    #[test]
    fn linux_atspi_not_readable_is_hidden_like_doctor() {
        assert_eq!(
            on_linux(true, AtspiRead::NotReadable),
            Support::Unsupported(OLD_ATSPI)
        );
        // `doctor()` names the same read the same way.
        assert_eq!(
            atspi_shortfall(&AtspiRead::NotReadable).as_deref(),
            Some("not readable")
        );
    }

    #[test]
    fn linux_atspi_timeout_is_offered() {
        assert_eq!(on_linux(true, AtspiRead::TimedOut), Support::Supported);
    }

    #[test]
    fn windows_needs_no_grant() {
        assert_eq!(
            decide_machine(Platform::Windows, present, unasked, unasked),
            Support::Supported
        );
    }

    #[tokio::test]
    async fn a_pinned_answer_is_what_the_builtin_gives() {
        let def = crate::builtin_server("computercontroller").expect("Copilot's entry");
        for pinned in [
            Support::Supported,
            Support::Unsupported(MISSING_RUNTIME),
            Support::NotAllowedYet(NOT_ALLOWED_YET),
        ] {
            test_support::pin(Some(pinned));
            assert_eq!((def.machine_supported)().await, pinned);
        }
        test_support::pin(None);
        // Every other builtin works wherever Biorouter runs.
        for (name, other) in crate::BUILTIN_EXTENSIONS.iter() {
            if *name != "computercontroller" {
                assert_eq!(
                    (other.machine_supported)().await,
                    Support::Supported,
                    "{name}"
                );
            }
        }
    }
}
