//! No command looks at the screen, asks which app or window is in front, or fakes input (wave 1e).
//!
//! A chat with no desktop tool once named the front app through `osascript` in the shell, with
//! no card for the person to answer. So in every chat, whatever its tier or approval mode, a
//! command or a script is refused when it:
//!
//! * captures the screen (`screencapture`, `scrot`, `grim`, `ffmpeg -f x11grab`, `ImageGrab`);
//! * reads which app or window is in front, or lists other apps' windows (`lsappinfo front`,
//!   `xdotool getactivewindow`, `wmctrl -l`, System Events' `frontmost`, `MainWindowTitle`);
//! * fakes clicks or key presses (`cliclick`, `xdotool key`, `ydotool`, `pyautogui`,
//!   `SendKeys`, System Events' `keystroke`).
//!
//! Two rules decide it, and [`super::resolve`] applies them wherever it already reads a
//! command: Rule P names the program a command runs ([`program_controls_desktop`]), and Rule C
//! reads code text ([`code_controls_desktop`]): an interpreter's inline code, a here-document
//! body that is not data, a here-string or printed text a code reader takes, a PowerShell line,
//! a dispatch argument named for code or a script ([`is_code_key`]), a package runner's words
//! and package ([`package_runner`]), and a script file a code reader runs (with the command's own
//! text when the command may write that script first).
//!
//! An interface's own name (`pyautogui`, `CGWindowListCopyWindowInfo`) is read anywhere in code,
//! because prose does not use it. Words prose does use are read only in their code shape: System
//! Events as a quoted app name, `path to frontmost application`, `mss`, `keyboard` and `mouse` in
//! an import statement, and a program's name in lower case where a command starts.
//!
//! This is accident prevention for a cooperative model, like the rest of the secret guard. It
//! reads what a command says; it does not chase encodings, and a program that builds the word
//! at run time is not seen. Opening a file or an app, a notification, a named app's own Apple
//! Events, the clipboard, and installing, finding, reading or testing these tools stay allowed.

use std::io::Read;
use std::path::Path;

use once_cell::sync::Lazy;
use regex::Regex;

/// Programs that do nothing but capture the screen, name the front app or window, list
/// windows, or fake input. Refused whatever their arguments, unless every argument asks for
/// help or the version ([`HELP_WORDS`]).
pub(super) const PROGRAMS: &[&str] = &[
    // macOS.
    "screencapture",
    "cliclick",
    "lsappinfo",
    "peekaboo",
    // Linux, X11.
    "xdotool",
    "xte",
    "xvkbd",
    "wmctrl",
    "xwininfo",
    "xprop",
    "xlsclients",
    "xwd",
    "scrot",
    "maim",
    "gnome-screenshot",
    "spectacle",
    "flameshot",
    "ksnip",
    "xfce4-screenshooter",
    "mate-screenshot",
    // Linux, Wayland.
    "ydotool",
    "ydotoold",
    "wtype",
    "dotool",
    "dotoolc",
    "kdotool",
    "grim",
    "grimshot",
    "hyprshot",
    "wayshot",
    "wf-recorder",
    "wl-screenrec",
    // Windows.
    "nircmd",
    "nircmdc",
    // Any system: python-mss's command line.
    "mss",
];

/// Windows automation programs, known by the start of their name (`AutoHotkey64.exe`,
/// `AutoIt3_x64.exe`).
pub(super) const PROGRAM_PREFIXES: &[&str] = &["autohotkey", "autoit3"];

/// Scripts for those programs, which Windows runs by their association (`start send.ahk`).
const SCRIPT_SUFFIXES: &[&str] = &[".ahk", ".au3"];

/// Programs refused only for some arguments ([`program_controls_desktop`]).
const BY_ARGUMENTS: &[&str] = &[
    "import",
    "magick",
    "gm",
    "ffmpeg",
    "avconv",
    "gst-launch-1.0",
    "gst-launch",
    "tasklist",
    "qdbus",
    "qdbus-qt5",
    "qdbus6",
    "dbus-send",
    "gdbus",
    "busctl",
    "hyprctl",
    "swaymsg",
];

/// Programs that start another program from their own arguments ([`launched`]).
const LAUNCHERS: &[&str] = &["cmd", "start", "start-process", "saps"];

/// Arguments that only ask for help or the version, compared lowercased.
const HELP_WORDS: &[&str] = &[
    "-h",
    "--help",
    "-help",
    "-?",
    "/?",
    "--version",
    "-version",
    "-v",
    "help",
    "version",
];

/// Programs other than the shells whose operands are script files, and whose here-strings,
/// piped text and here-documents are code ([`runs_code`]).
const CODE_READERS: &[&str] = &[
    "source",
    ".",
    "node",
    "nodejs",
    "bun",
    "deno",
    "tsx",
    "ts-node",
    "ruby",
    "perl",
    "php",
    "lua",
    "luajit",
    "julia",
    "rscript",
    "r",
    "osascript",
    "osacompile",
    "swift",
    "pwsh",
    "powershell",
    "cscript",
    "wscript",
    "cmd",
    "java",
    "go",
];

/// Programs every word after which is code: `-e`, `-Command` and bare words alike. Option
/// words carry no API word, so judging the whole tail is safe. A package runner's words are
/// judged the same way ([`package_runner`]).
pub(super) const JUDGE_ARGUMENTS: &[&str] = &[
    "osascript",
    "osacompile",
    "swift",
    "pwsh",
    "powershell",
    "cscript",
    "wscript",
];

/// What a file is called when it is a script a code reader may run.
const SCRIPT_EXTENSIONS: &[&str] = &[
    "py",
    "pyw",
    "js",
    "mjs",
    "cjs",
    "ts",
    "mts",
    "cts",
    "rb",
    "pl",
    "pm",
    "php",
    "lua",
    "jl",
    "r",
    "swift",
    "java",
    "go",
    "ps1",
    "psm1",
    "applescript",
    "scpt",
    "jxa",
    "sh",
    "bash",
    "zsh",
    "ksh",
    "fish",
    "command",
    "tool",
    "bat",
    "cmd",
    "vbs",
    "vbe",
    "wsf",
    "ahk",
    "au3",
];

/// How much of a script file is read: its first MiB.
pub(super) const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;

/// How many script files one scan reads; a cost bound, not an ambiguity.
pub(super) const MAX_SCRIPT_FILES: usize = 16;

/// Capture devices `ffmpeg` and GStreamer read the screen through.
const CAPTURE_DEVICES: &[&str] = &[
    "x11grab",
    "gdigrab",
    "kmsgrab",
    "ddagrab",
    "avfoundation",
    "ximagesrc",
    "pipewiresrc",
    "d3d11screencapturesrc",
    "dx9screencapsrc",
    "gdiscreencapsrc",
    "avfvideosrc",
];

/// D-Bus names and methods that capture the screen or name the front window.
const DBUS_WORDS: &[&str] = &[
    "screenshot",
    "screencast",
    "remotedesktop",
    "org.gnome.shell.introspect",
    "org.gnome.shell.eval",
    "activewindow",
    "querywindowinfo",
];

/// What ImageMagick's `import` writes when it captures the screen.
const IMAGE_EXTENSIONS: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".gif", ".bmp", ".tif", ".tiff", ".webp", ".ppm", ".pnm", ".xwd",
    ".miff", ".pdf", ".ps",
];

/// A program word as a name: quotes trimmed (the Windows reading keeps them), the last path
/// component (`/` and `\` both separate), lowercased, `.exe` taken off.
pub(super) fn bare_name(word: &str) -> String {
    let trimmed = word.trim_matches(['"', '\'']);
    let base = trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    match base.strip_suffix(".exe") {
        Some(stem) => stem.to_string(),
        None => base,
    }
}

/// Every name the rules know, for a glob in a program word ([`super::resolve`]'s
/// `program_glob_names`): `/usr/sbin/screenc*` in a folder too large to list.
pub(super) fn known_programs() -> impl Iterator<Item = &'static str> {
    PROGRAMS
        .iter()
        .chain(BY_ARGUMENTS)
        .chain(LAUNCHERS)
        .chain(&[
            "autohotkey",
            "autohotkey64",
            "autohotkey32",
            "autoit3",
            "autoit3_x64",
        ])
        .copied()
}

/// Whether the words before a program make the command a lookup: `command -v xdotool` and
/// `command -V xdotool` name the program and run nothing.
pub(super) fn is_lookup(before: &[String]) -> bool {
    let Some(at) = before.iter().position(|w| bare_name(w) == "command") else {
        return false;
    };
    before[at + 1..].iter().any(|w| {
        w.strip_prefix('-')
            .is_some_and(|cluster| !cluster.starts_with('-') && cluster.contains(['v', 'V']))
    })
}

fn is_desktop_program(name: &str) -> bool {
    PROGRAMS.contains(&name)
        || PROGRAM_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
        || SCRIPT_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
}

/// Rule P: whether program `name` ([`bare_name`]) with these arguments controls the desktop.
/// Each argument is every reading the shell may give it. A program named for a desktop library
/// counts like [`PROGRAMS`] (`uvx pyautogui`, which the resolver reads as running `pyautogui`).
pub(super) fn program_controls_desktop(name: &str, args: &[Vec<String>]) -> bool {
    let args: Vec<Vec<String>> = args
        .iter()
        .map(|readings| readings.iter().map(|r| r.to_lowercase()).collect())
        .collect();
    let help_only = !args.is_empty()
        && args
            .iter()
            .all(|readings| readings.iter().all(|r| HELP_WORDS.contains(&r.as_str())));
    if is_desktop_program(name) || CODE_API.is_match(name) {
        return !help_only;
    }
    let any = |test: &dyn Fn(&str) -> bool| args.iter().flatten().any(|r| test(r));
    match name {
        "import" => captures_with_import(&args),
        "magick" | "gm" => {
            args.first()
                .is_some_and(|first| first.iter().any(|r| r == "import"))
                && captures_with_import(&args[1..])
        }
        "ffmpeg" | "avconv" | "gst-launch-1.0" | "gst-launch" => {
            any(&|r| CAPTURE_DEVICES.iter().any(|device| r.contains(device)))
        }
        "tasklist" => any(&|r| r == "/v" || r == "-v" || r.contains("windowtitle")),
        "qdbus" | "qdbus-qt5" | "qdbus6" | "dbus-send" | "gdbus" | "busctl" => {
            any(&|r| DBUS_WORDS.iter().any(|word| r.contains(word)))
        }
        "hyprctl" => any(&|r| matches!(r, "activewindow" | "clients" | "dispatch")),
        "swaymsg" => any(&|r| r.contains("get_tree") || r == "seat"),
        _ => false,
    }
}

/// ImageMagick's `import` captures the screen with `-window` or `-screen`, or when it writes an
/// image. `import os`, a Python line read as a shell command, writes none.
fn captures_with_import(args: &[Vec<String>]) -> bool {
    args.iter().flatten().any(|r| {
        r == "-window"
            || r == "-screen"
            || (!r.starts_with('-') && IMAGE_EXTENSIONS.iter().any(|ext| r.ends_with(ext)))
    })
}

/// The command lines a launcher starts, each a list of words: `cmd /c LINE` (split at `&` and
/// `|`), `start PROGRAM …` after any `/` options and an empty title, `Start-Process -FilePath
/// PROGRAM` or its first operand, with the words of `-ArgumentList`. `args` is one reading of
/// each word after the launcher.
pub(super) fn launched(name: &str, args: &[String]) -> Vec<Vec<String>> {
    match name {
        "cmd" => {
            let Some(at) = args
                .iter()
                .position(|w| w.eq_ignore_ascii_case("/c") || w.eq_ignore_ascii_case("/k"))
            else {
                return Vec::new();
            };
            args[at + 1..]
                .join(" ")
                .split(['&', '|'])
                .map(split_words)
                .filter(|line| !line.is_empty())
                .collect()
        }
        "start" => {
            let mut operands = args.iter().skip_while(|w| w.starts_with('/'));
            let mut first = operands.next();
            if first.is_some_and(|w| w.is_empty()) {
                first = operands.next();
            }
            match first {
                Some(program) => vec![std::iter::once(program).chain(operands).cloned().collect()],
                None => Vec::new(),
            }
        }
        "start-process" | "saps" => start_process(args).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// `Start-Process`'s program and the words of its `-ArgumentList`.
fn start_process(args: &[String]) -> Option<Vec<String>> {
    // Its options that take no value; every other `-Name` takes the next word.
    const SWITCHES: &[&str] = &[
        "-nonewwindow",
        "-passthru",
        "-wait",
        "-usenewenvironment",
        "-loaduserprofile",
    ];
    let mut program = None;
    let mut arguments = Vec::new();
    let mut k = 0;
    while let Some(word) = args.get(k) {
        let lower = word.to_lowercase();
        let value = args.get(k + 1);
        if lower.starts_with('-') && !SWITCHES.contains(&lower.as_str()) {
            if lower.len() > 2 && "-filepath".starts_with(&lower) {
                program = value.cloned();
            } else if lower.len() > 2 && "-argumentlist".starts_with(&lower) {
                arguments.extend(value.map(|v| split_words(v)).unwrap_or_default());
            }
            k += 2;
        } else {
            if !lower.starts_with('-') && program.is_none() {
                program = Some(word.clone());
            }
            k += 1;
        }
    }
    let mut line = vec![program?];
    line.extend(arguments);
    Some(line)
}

/// Words split at blanks and `,`, with the quotes around each taken off.
fn split_words(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || c == ',')
        .map(|w| w.trim_matches(['"', '\'']).to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Rule C's three patterns, in [`code_controls_desktop`]'s order. System Events counts as a
/// quoted app name (`application "System Events"`, `Application('System Events')`, escaped
/// `\"System Events\"`), not inside a sentence ("System events per hour").
static CODE_API: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r#"(?i:["']system\s+events(?:\.app)?\\?["'])|(?i:com\.apple\.systemevents)"#,
        r"|\bfrontmost(?:Application|App)\b|(?i:\bpath\s+to\s+frontmost\s+application\b)",
        r"|(?i:\bwhose\s+frontmost\b)|(?i:\bfrontmost\s+(?:is|=)\s*true\b)|\bactiveApplication\b",
        r"|\bCGWindowList\w*|\bCGDisplay(?:CreateImage|Stream)\w*|\bCGEventPost\w*|\bCGEventCreate\w*Event\b",
        r"|\bCGEvent\s*\(\s*(?:keyboard|mouse|scrollWheel)EventSource|\bAXUIElement\w*",
        r"|\bSC(?:ShareableContent|ScreenshotManager|Stream)\b",
        r"|\bpyautogui\b|\bpynput\b|\bImageGrab\b|\bpyscreenshot\b|\bpyscreeze\b|\bpywinauto\b",
        r"|\bpygetwindow\b|\bpydirectinput\b|\bautopy\b",
        r"|\brobotjs\b|\bnut-js\b|@nut-tree|\bscreenshot-desktop\b|\bactive-win\b|\bget-windows\b",
        r"|\brobotgo\b|\bjava\.awt\.Robot\b|\bcreateScreenCapture\b",
        r"|\bCopyFromScreen\b|\bGetDesktopWindow\b|\bSendKeys\b|\bSendInput\b|\bkeybd_event\b",
        r"|\bmouse_event\b|\bSetCursorPos\b|\bGetForegroundWindow\b|\bAppActivate\b",
        r"|System\.Windows\.Automation|\bUIAutomation\w*|\bEnumWindows\b|\bGetWindowText\w*|\bMainWindowTitle\b",
        r"|_NET_ACTIVE_WINDOW|_NET_CLIENT_LIST|\bXGetInputFocus\b|\bXTestFake\w*|\bxdo_\w+",
        r"|org\.freedesktop\.portal\.(?:Screenshot|ScreenCast|RemoteDesktop)|org\.gnome\.Shell\.(?:Screenshot|Introspect|Eval)",
        r"|\b(?:x11grab|gdigrab|kmsgrab|ddagrab|ximagesrc|d3d11screencapturesrc|gdiscreencapsrc|dx9screencapsrc)\b",
        r"|(?i:\bimport\s+-(?:window|screen)\b)|(?i:\btasklist(?:\.exe)?\b[^\n]*\s[/-]v\b)",
        r"|(?i:\.(?:ahk|au3)\b)",
    ))
    .expect("static regex")
});

/// Modules whose names are ordinary words (`mss`, `keyboard`, `mouse`), judged only in a Python
/// import statement: one that starts a line, follows `;` or a quote (code a shell command writes,
/// `echo 'import mss' > x.py`), and is shaped like one (`from keyboard import send`, `import mss`,
/// `import os, mouse as m`, `import mss  # …`). So prose in a comment, a string or a title
/// ("counts from mouse cortex", "import mouse data") is not read as one.
static CODE_IMPORT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r#"(?m)(?:^|[;"'`])[ \t]*(?:"#,
        r"(?P<from>from[ \t]+(?:mss|keyboard|mouse)(?:\.\w+)*[ \t]+import)\b",
        r"|(?P<import>import[ \t]+(?:[\w. \t]*,[ \t]*)*(?:mss|keyboard|mouse)(?:\.\w+)*)",
        r#"(?:[ \t]+as[ \t]+\w+)?[ \t]*(?:$|[\r;,#"'`])"#,
        r")",
    ))
    .expect("static regex")
});

/// A program from [`PROGRAMS`] (not `mss`) or [`PROGRAM_PREFIXES`] where a command starts: at
/// the start of a quoted string, a backquote, a line or a shell command (`subprocess.run(["xdotool",
/// …])`, `os.system('scrot s.png')`, a line `grim out.png` in a shell script). It is written as a
/// command writes it: in lower case, or in any case with `.exe` (`NirCmd.exe`), so a capitalized
/// word in prose (`print('Grim reading')`) is not one.
static PROGRAM_START: Lazy<Regex> = Lazy::new(|| {
    let names: Vec<String> = PROGRAMS
        .iter()
        .filter(|name| **name != "mss")
        .map(|name| regex::escape(name))
        .chain(
            PROGRAM_PREFIXES
                .iter()
                .map(|prefix| format!(r"{prefix}\w*")),
        )
        .collect();
    Regex::new(&format!(
        r#"(?m)(?:^|[;&|(`]|\$\(|["']|\b(?:then|do|sudo|exec|nohup|xargs|env)\s)\s*(?:[^\s"'`;&|()]*[/\\])?(?P<program>(?:{names})(?:\.exe)?|(?i:(?:{names})\.exe))(?:$|[\s"'`;&|)])"#,
        names = names.join("|")
    ))
    .expect("static regex")
});

/// Rule C: the words in `text` that capture the screen, name the front app or window, list
/// windows or fake input, as the text writes them; `None` when there are none.
pub(super) fn code_controls_desktop(text: &str) -> Option<String> {
    if let Some(found) = CODE_API.find(text) {
        return Some(found.as_str().to_string());
    }
    let import = CODE_IMPORT
        .captures(text)
        .and_then(|caps| caps.name("from").or_else(|| caps.name("import")));
    if let Some(found) = import {
        return Some(found.as_str().to_string());
    }
    PROGRAM_START
        .captures(text)
        .and_then(|caps| caps.name("program"))
        .map(|found| found.as_str().to_string())
}

/// Whether a command line reads as PowerShell, which the Windows Developer shell runs and the
/// guard otherwise reads with shell grammars. Deciding only that the line is read as code: a
/// refusal still needs one of Rule C's words.
pub(super) fn looks_like_powershell(text: &str) -> bool {
    static MARKER: Lazy<Regex> = Lazy::new(|| {
        Regex::new(
            r#"(?i)\]::|\$_\b|(?:^|[^\w"'-])(?:add-type|new-object|get-process|gps|start-process|saps|get-ciminstance|get-wmiobject|select-object|where-object|invoke-expression|iex)\b"#,
        )
        .expect("static regex")
    });
    MARKER.is_match(text)
}

/// A dispatch argument whose value is code or a script a tool runs: a name whose last word is
/// `code` or `script`, in any spelling (`code`, `python_code`, `script`, `apple-script`,
/// `appleScript`). Not a word that only ends in those letters (`barcode`, `transcript`).
pub(super) fn is_code_key(key: &str) -> bool {
    ["code", "script"].iter().any(|word| {
        let lower = key.to_ascii_lowercase();
        let Some(head) = lower.strip_suffix(word) else {
            return false;
        };
        let (before, last) = key.split_at(head.len());
        let camel = last.starts_with(|c: char| c.is_ascii_uppercase())
            && before.ends_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit());
        head.is_empty() || head.ends_with(['_', '-']) || camel
    })
}

/// A package runner fetches the package its words name and runs it (`npx screenshot-desktop`,
/// `pnpm dlx robotjs`, `uvx mss@9.0.1`, `pipx run mss`, `uv tool run mss`). `names` are a
/// command's words as names ([`bare_name`]), starting at the runner: how many words of its own
/// the runner takes before its package's, or `None` when the first word is no runner.
pub(super) fn package_runner(names: &[String]) -> Option<usize> {
    let name = |k: usize| names.get(k).map(String::as_str);
    match (name(0)?, name(1), name(2)) {
        ("npx" | "bunx" | "pnpx" | "uvx", _, _) => Some(0),
        ("npm" | "pnpm" | "yarn" | "bun", Some("exec" | "dlx" | "x"), _) => Some(1),
        ("pipx", Some("run"), _) => Some(1),
        ("uv", Some("tool"), Some("run")) => Some(2),
        _ => None,
    }
}

/// The package a runner fetches, as the import Rule C reads, its version taken off:
/// `robotjs@0.6` and `mss==9.0.1` import `robotjs` and `mss`.
pub(super) fn package_import(package: &str) -> String {
    let name = package
        .char_indices()
        .skip(1)
        .find(|(_, c)| "@=<>~![".contains(*c))
        .and_then(|(at, _)| package.get(..at))
        .unwrap_or(package);
    format!("import {name}")
}

/// Python, under any of its names (`py`, `python3.12`, `pypy3`).
pub(super) fn is_python(name: &str) -> bool {
    name == "py" || name.starts_with("python") || name.starts_with("pypy")
}

/// A program other than a shell whose operands are script files and whose here-strings and
/// piped text are code.
pub(super) fn runs_code(name: &str) -> bool {
    let name = name.strip_suffix(".exe").unwrap_or(name);
    is_python(name) || CODE_READERS.contains(&name)
}

/// Whether `text` ends in a script's extension (`shot.py`, `uv run shot.py`).
pub(super) fn has_script_extension(text: &str) -> bool {
    Path::new(text.trim_matches(['"', '\'']))
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| SCRIPT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// What a script file a code reader runs says, judged by Rule C: the words it was refused for
/// and where, or `None`. Only a regular file with a script's extension or a `#!` line is read
/// (any file `osascript` runs, `compiled`), and only its first MiB. A compiled AppleScript
/// cannot be read, so one with a NUL byte fails closed. A file that cannot be opened is not
/// read: the shell runs as the daemon's user and could not open it either.
pub(super) fn judge_script(path: &Path, compiled: bool) -> Option<String> {
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut head = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_SCRIPT_BYTES)
        .read_to_end(&mut head)
        .ok()?;
    let name = path.to_string_lossy();
    if !(compiled || has_script_extension(&name) || head.starts_with(b"#!")) {
        return None;
    }
    let compiled = compiled
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("scpt"));
    if compiled && head.contains(&0) {
        return Some(format!("{name} (compiled; cannot be read)"));
    }
    code_controls_desktop(&String::from_utf8_lossy(&head)).map(|word| format!("{word} in {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(args: &[&str]) -> Vec<Vec<String>> {
        args.iter().map(|a| vec![a.to_string()]).collect()
    }

    #[test]
    fn programs_by_name_and_by_arguments() {
        for (name, args) in [
            ("screencapture", &["-x", "s.png"][..]),
            ("lsappinfo", &["front"]),
            ("xdotool", &["key", "ctrl+c"]),
            ("nircmd", &["savescreenshot", "s.png"]),
            ("autohotkey64", &["send.ahk"]),
            ("autoit3_x64", &["send.au3"]),
            ("send.ahk", &[]),
            ("import", &["-window", "root", "s.png"]),
            ("import", &["s.png"]),
            ("magick", &["import", "-screen", "s.png"]),
            ("ffmpeg", &["-f", "x11grab", "-i", ":0.0", "s.png"]),
            ("ffmpeg", &["-f", "avfoundation", "-i", "1", "s.png"]),
            ("gst-launch-1.0", &["ximagesrc", "!", "pngenc"]),
            ("tasklist", &["/V"]),
            ("tasklist", &["/fi", "WINDOWTITLE eq x"]),
            ("gdbus", &["call", "--dest", "org.gnome.Shell.Screenshot"]),
            (
                "busctl",
                &["--user", "call", "org.kde.KWin", "/KWin", "queryWindowInfo"],
            ),
            ("hyprctl", &["activewindow"]),
            ("swaymsg", &["-t", "get_tree"]),
            ("swaymsg", &["seat", "-", "cursor", "press", "button1"]),
            ("pyautogui", &[]),
            ("screenshot-desktop", &["out.png"]),
        ] {
            assert!(
                program_controls_desktop(name, &words(args)),
                "{name} {args:?}"
            );
        }
        for (name, args) in [
            ("xdotool", &["--version"][..]),
            ("screencapture", &["-h"]),
            ("import", &["os"]),
            ("import", &["numpy", "as", "np"]),
            ("magick", &["in.png", "out.jpg"]),
            ("ffmpeg", &["-i", "in.mp4", "out.mp4"]),
            ("tasklist", &["/fo", "csv"]),
            (
                "gdbus",
                &["introspect", "--dest", "org.freedesktop.Notifications"],
            ),
            ("qdbus", &["org.kde.KWin"]),
            ("hyprctl", &["monitors"]),
            ("swaymsg", &["reload"]),
            ("open", &["-a", "Preview"]),
            ("notepad", &[]),
            ("pyautogui", &["--help"]),
            ("ruff", &["check", "."]),
        ] {
            assert!(
                !program_controls_desktop(name, &words(args)),
                "{name} {args:?}"
            );
        }
        assert_eq!(bare_name("\"C:\\Tools\\NirCmd.exe\""), "nircmd");
        assert_eq!(bare_name("/usr/sbin/screencapture"), "screencapture");
        assert!(is_lookup(&["command".into(), "-v".into()]));
        assert!(is_lookup(&["command".into(), "-pV".into()]));
        assert!(!is_lookup(&["command".into()]));
        assert!(!is_lookup(&["sudo".into(), "-v".into()]));
    }

    #[test]
    fn launchers() {
        let line = |args: &[&str]| args.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert_eq!(
            launched(
                "cmd",
                &line(&["/s", "/C", "cd x & nircmd sendkeypress enter"])
            ),
            vec![
                line(&["cd", "x"]),
                line(&["nircmd", "sendkeypress", "enter"])
            ]
        );
        assert_eq!(
            launched("start", &line(&["/b", "", "send.ahk"])),
            vec![line(&["send.ahk"])]
        );
        assert_eq!(
            launched(
                "start-process",
                &line(&[
                    "-WindowStyle",
                    "Hidden",
                    "nircmd",
                    "-ArgumentList",
                    "savescreenshot s.png"
                ])
            ),
            vec![line(&["nircmd", "savescreenshot", "s.png"])]
        );
        assert_eq!(
            launched("saps", &line(&["-Wait", "-FilePath", "notepad.exe"])),
            vec![line(&["notepad.exe"])]
        );
        assert!(launched("cmd", &line(&["/?"])).is_empty());
        let runner = |names: &[&str]| package_runner(&line(names));
        assert_eq!(runner(&["npx", "-y", "robotjs"]), Some(0));
        assert_eq!(runner(&["pnpm", "dlx", "robotjs"]), Some(1));
        assert_eq!(runner(&["uv", "tool", "run", "mss"]), Some(2));
        assert_eq!(runner(&["npm", "install", "robotjs"]), None);
        assert_eq!(runner(&["uv", "tool", "install", "mss"]), None);
        assert_eq!(package_import("mss==9.0.1"), "import mss");
        assert_eq!(
            package_import("@nut-tree/nut-js@4"),
            "import @nut-tree/nut-js"
        );
    }

    #[test]
    fn code_text_rows() {
        for text in [
            "tell application \"System Events\" to keystroke \"v\"",
            "path to frontmost application as text",
            "first application process whose frontmost is true",
            "every process where frontmost = true",
            "NSWorkspace.sharedWorkspace().frontmostApplication()",
            "Quartz.CGWindowListCopyWindowInfo(0, 0)",
            "CGEvent(keyboardEventSource: nil, virtualKey: 9, keyDown: true)",
            "import pyautogui",
            "from PIL import ImageGrab",
            "import mss",
            "from pynput.mouse import Controller",
            "import os; import mss",
            "    from keyboard import add_hotkey",
            "import mouse as m",
            "import mss.tools",
            "import time, keyboard",
            "from mss import mss",
            "import mss  # grabs the screen",
            "require('robotjs')",
            "new java.awt.Robot().createScreenCapture(r)",
            "[System.Windows.Forms.SendKeys]::SendWait('^c')",
            "$g.CopyFromScreen(0,0,0,0,$b.Size)",
            "(Get-Process).MainWindowTitle",
            "subprocess.run(['xdotool', 'key', 'a'])",
            "os.system('scrot s.png')",
            "`xdotool key a`",
            "do shell script \"screencapture -x s.png\"",
            "Process.Start(\"C:\\\\Tools\\\\nircmd.exe\", \"savescreenshot s.png\")",
            "grim out.png",
            "if true; then wmctrl -l; fi",
            "Run, send.ahk",
            "Process.Start(\"C:\\\\Tools\\\\NirCmd.exe\")",
            "Application('System Events').processes()",
            "tell app \"system events\" to keystroke \"v\"",
            "NSAppleScript(source: \"tell application \\\"System Events\\\" to keystroke \\\"v\\\"\")",
            "SBApplication.applicationWithName_(\"System Events\")",
            "echo 'import mss' > x.py",
            "python3 -c \"import os; import mouse\"",
        ] {
            assert!(code_controls_desktop(text).is_some(), "{text}");
        }
        for text in [
            "print('use xdotool from a terminal')",
            "# xdotool is a tool",
            "driver.find_element(By.ID, 'q').send_keys('x')",
            "el.sendKeys('x')",
            "import AVFoundation",
            "import keyboards_layouts",
            "counts = stats[\"mss\"]",
            "move the frontmost layer up",
            "tell application \"Music\" to pause",
            "display notification \"Done\"",
            "page.screenshot({path: 's.png'})",
            "import numpy as np",
            "print(os.getcwd())",
            "# Load counts from mouse cortex samples",
            "ggtitle(\"Cells from mouse brain\")",
            "data imported from mouse liver",
            "\"\"\"Counts\nfrom mouse cortex samples.\"\"\"",
            "import mouse data first",
            "x <- read.csv('from mouse.csv')",
            "# shortcuts from keyboard layouts; import keyboard data",
            "print('import mouse data')",
            "print('Grim reading')",
            "msg = 'Maim damage'",
            "cat('Spectacle of data')",
            "print(\"Peekaboo!\")",
            "print('frontmost window of the study')",
            "cat('System events per hour')",
            "the frontmost application in the figure",
        ] {
            assert_eq!(code_controls_desktop(text), None, "{text}");
        }
    }

    #[test]
    fn powershell_markers() {
        for text in [
            "Add-Type -AssemblyName System.Windows.Forms",
            "[System.Windows.Forms.Clipboard]::GetText()",
            "Get-Process | Where-Object { $_.MainWindowTitle }",
            "$w = New-Object -ComObject WScript.Shell",
            "gps | select-object name",
            "iex $code",
        ] {
            assert!(looks_like_powershell(text), "{text}");
        }
        for text in [
            "ls -la",
            "git log --oneline",
            "echo \"Start-Process\"",
            "python3 -c 'print(1)'",
        ] {
            assert!(!looks_like_powershell(text), "{text}");
        }
        for key in [
            "code",
            "Python_Code",
            "CODE",
            "script",
            "apple_script",
            "apple-script",
            "appleScript",
            "JavaScript",
            "pythonCode",
        ] {
            assert!(is_code_key(key), "{key}");
        }
        for key in [
            "barcode",
            "file_text",
            "codec",
            "description",
            "transcript",
            "manuscript",
            "subscription",
            "command",
            "BARCODE",
        ] {
            assert!(!is_code_key(key), "{key}");
        }
    }

    #[test]
    fn script_files() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let shot = write("shot.py", b"import pyautogui\n");
        assert!(judge_script(&shot, false).is_some_and(|w| w.starts_with("pyautogui in ")));
        let shebang = write("shot", b"#!/bin/sh\nscreencapture -x s.png\n");
        assert!(judge_script(&shebang, false).is_some());
        let notes = write("notes.md", b"Use xdotool or pyautogui.\n");
        assert_eq!(judge_script(&notes, false), None, "not a script");
        let compiled = write("x.scpt", b"FasdUAS\x00\x01");
        assert!(judge_script(&compiled, false)
            .is_some_and(|w| w.ends_with("(compiled; cannot be read)")));
        let compiled_bare = write("compiled", b"FasdUAS\x00\x01");
        assert!(judge_script(&compiled_bare, true).is_some());
        assert_eq!(judge_script(&compiled_bare, false), None);
        assert_eq!(judge_script(&dir.path().join("missing.py"), false), None);
        assert_eq!(judge_script(dir.path(), false), None, "a folder");
        assert!(has_script_extension("shot.PY") && !has_script_extension("notes.md"));
    }
}
