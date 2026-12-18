//! The Linux desktop facts Biorouter Copilot reads with a short-lived system tool. Linux only,
//! so none of these children can open a console window on Windows.

use super::support::AtspiRead;

/// logind's `LockedHint` for this session, read through `loginctl` with a short bound. An
/// unreadable answer is not treated as locked: AT-SPI reaches no app behind a GNOME or KDE lock
/// screen anyway.
pub fn screen_locked() -> bool {
    let Some(session) = std::env::var_os("XDG_SESSION_ID") else {
        return false;
    };
    let Ok(mut child) = std::process::Command::new("loginctl")
        .arg("show-session")
        .arg(session)
        .args(["-p", "LockedHint", "--value"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
    let mut output = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        use std::io::Read;
        let _ = stdout.read_to_string(&mut output);
    }
    output.trim() == "yes"
}

/// The installed `at-spi2-core` version, read from the package manager.
///
/// `deadline` bounds the whole read, every package manager tried together: past it the child is
/// killed and the answer is [`AtspiRead::TimedOut`]. `None` waits for each one, which is what
/// `doctor()` has always done. A package manager that is missing or does not know the package is
/// passed over; when none answers, the version is [`AtspiRead::NotReadable`].
pub fn atspi_read(deadline: Option<std::time::Duration>) -> AtspiRead {
    let deadline = deadline.map(|bound| std::time::Instant::now() + bound);
    for (program, args) in [
        ("dpkg-query", vec!["-W", "-f=${Version}", "at-spi2-core"]),
        ("rpm", vec!["-q", "--qf", "%{VERSION}", "at-spi2-core"]),
        ("pacman", vec!["-Q", "at-spi2-core"]),
    ] {
        let mut command = std::process::Command::new(program);
        command
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let output = match deadline {
            None => command.output(),
            Some(deadline) => match output_before(command, deadline) {
                Some(output) => output,
                None => return AtspiRead::TimedOut,
            },
        };
        let Ok(output) = output else {
            continue;
        };
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            let version = text.split_whitespace().last().unwrap_or_default();
            let version = version.split(':').next_back().unwrap_or(version);
            if version.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                return AtspiRead::Found(version.to_owned());
            }
        }
    }
    AtspiRead::NotReadable
}

/// `command`'s output, or `None` when it is still running at `deadline` (it is then killed). A
/// command that cannot be started is an `Err` inside, as from [`std::process::Command::output`].
fn output_before(
    mut command: std::process::Command,
    deadline: std::time::Instant,
) -> Option<std::io::Result<std::process::Output>> {
    let mut child = match command.stdout(std::process::Stdio::piped()).spawn() {
        Ok(child) => child,
        Err(error) => return Some(Err(error)),
    };
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return Some(child.wait_with_output()),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Err(error) => return Some(Err(error)),
        }
    }
}
