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
//! A dispatch argument under any other name (`source`, `applescript`, `payload`) is judged by
//! what it says, not by its name ([`read_value`]): text that reads as code is read by Rule C
//! ([`code_value_controls_desktop`]), and text that reads as a shell script is read as the
//! command it is. Text that starts as prose is not judged. Text a tool writes or types
//! (`file_text`, `content`, `text`) is not a run, so it is not judged ([`is_text_key`]).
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
/// `\"System Events\"` and escaped twice, `\\"System Events\\"`, as Python source writes it in
/// a shell's string), not inside a sentence ("System events per hour").
static CODE_API: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r#"(?i:["']system\s+events(?:\.app)?\\*["'])|(?i:com\.apple\.systemevents)"#,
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
    program_after(
        r#"(?:^|[;&|(`]|\$\(|["']|\b(?:then|do|sudo|exec|nohup|xargs|env)\s)\s*(?:[^\s"'`;&|()]*[/\\])?"#,
    )
});

/// A folder in front of a program's name (`/usr/sbin/`, `C:\Tools\`).
const FOLDER: &str = r#"[^\s"'`;&|()]*[/\\]"#;

/// A string literal's prefix in front of its quote: Python's `f`, `r`, `b`, `u` and their pairs,
/// C#'s `@` and `$`.
const STRING_PREFIX: &str = r"(?:[rRbBuUfF]{1,2}|[@$]{1,2})?";

/// The calls that start a program, in the languages a tool runs code in (Lua's `os.execute`,
/// R's `system2`, PHP's `shell_exec`, Elixir's `System.cmd` and Ruby's `Open3` among them).
const RUN_CALLS: &str = concat!(
    "system|popen|Popen|run|call|check_call|check_output|getoutput|getstatusoutput|spawn",
    "|spawnSync|exec|execSync|execFile|execFileSync|execv|execvp|execve|execl|execlp|Start",
    "|Command|new|ProcessBuilder|create_subprocess_exec|create_subprocess_shell",
    "|execute|system2|shell_exec|passthru|proc_open|pcntl_exec|cmd|popen2|popen3",
    "|capture2|capture2e|capture3|pipeline",
);

/// A string's opening quote: a triple quote (`"""screencapture a.png"""`), then a single one.
const QUOTE: &str = r#"(?:"""|'''|["'])"#;

/// Programs that run the program after them, found where a program starts (`env`, `nice -n 10`,
/// `timeout 5`, `sudo`). Not `command`, whose `-v` only looks a program up.
const WRAPPERS: &str = concat!(
    "env|nice|nohup|sudo|doas|timeout|stdbuf|ionice|caffeinate|time|xargs|exec|arch|chrt",
    "|taskset|setsid|unbuffer",
);

/// [`WRAPPERS`] in front of a program, each with its options, numbers and `NAME=value` words,
/// in one string (`'timeout 5 scrot a.png'`) or as a list's items (`['/usr/bin/env', 'scrot']`,
/// `['nice', '-n', '10', 'scrot']`): the program behind them is found as if it came first.
static WRAPPED: Lazy<String> = Lazy::new(|| {
    let gap = format!(r#"(?:\s+|["']\s*,\s*{STRING_PREFIX}["'])"#);
    format!(
        r#"(?:(?:{FOLDER})?(?:{WRAPPERS})(?:\.exe)?{gap}(?:(?:-[^\s"',]*|\d[^\s"',]*|[A-Za-z_]\w*=[^\s"',]*){gap})*)*"#
    )
});

/// [`PROGRAM_START`] for an argument whose name does not say it is code
/// ([`code_value_controls_desktop`]): a program only where code starts it, never at the start of
/// a line or of a plain quoted word. Code starts one:
///
/// * inside a call that runs a program, its string in any prefix or a triple quote
///   (`subprocess.run(['screencapture', …])`, `os.system(r'xdotool key a')`, `run(f'scrot {p}')`,
///   `os.system("""scrot a.png""")`, `exec.Command("grim")`), in the calls with no parenthesis
///   (Ruby's and Perl's `system "screencapture"`, `Kernel.exec "scrot"`), as a keyword argument
///   (`Popen(executable='scrot')`, `{command: 'scrot'}`), or after `-c` (`['sh', '-c', 'xdotool
///   key a']`);
/// * after `do shell script` in any case, `Start-Process`, a notebook's `!`, or a shell word inside
///   a string (`;`, `&`, `|`, a backquote, `$(`, `sudo`);
/// * behind a wrapper such as `env`, `nice -n 10` or `timeout 5` in any of those places
///   ([`WRAPPED`]);
/// * with its folder (`"/usr/sbin/screencapture"`, `SHOT=/usr/sbin/screencapture`).
///
/// So a list of tools one per line and a label such as `'grim'` are not read as one there.
static PROGRAM_CALL: Lazy<Regex> = Lazy::new(|| {
    program_after(&format!(
        concat!(
            r#"(?:(?:[;&|`]|\$\(|\b(?:then|do|sudo|exec|nohup|xargs|env)\s|^[ \t]*!"#,
            r#"|\b(?i:start-process|saps)\s+(?:-FilePath\s+)?["']?)\s*{wrapped}(?:{folder})?"#,
            r#"|(?:\b(?:{calls})\s*\(\s*\[?|\b(?:system|exec|execute|spawn|popen)\s+"#,
            r#"|["']?\b(?:args|argv|executable|cmd|command|program)["']?\s*[=:]\s*\[?"#,
            r#"|-[A-Za-z]*c["']?\s*,?|\b(?i:shell\s+script)\s+)\s*{prefix}{quote}\s*{wrapped}(?:{folder})?"#,
            r#"|(?:^|[\s=(\[,:"'`]){folder})"#,
        ),
        folder = FOLDER,
        prefix = STRING_PREFIX,
        quote = QUOTE,
        calls = RUN_CALLS,
        wrapped = WRAPPED.as_str(),
    ))
});

/// A program put in a variable, as a string, a list's first item or a path (`cmd = ['screencapture',
/// '-x']`, `$exe = "nircmd.exe"`, `SHOT=/usr/sbin/screencapture`, `cmd = ['nice', 'scrot']`): the
/// variable is `var`. It counts only when the code then runs the variable ([`RUN_VARIABLE`]), so a
/// list of labels such as `labels = ['grim', 'maim']` is not read as one.
static PROGRAM_ASSIGNED: Lazy<Regex> = Lazy::new(|| {
    program_after(&format!(
        r#"(?:^|[^\w$.])(?P<var>\$?[A-Za-z_]\w*)\s*:?=\s*[\[({{]?\s*{prefix}(?:{quote})?\s*{wrapped}(?:{folder})?"#,
        folder = FOLDER,
        prefix = STRING_PREFIX,
        quote = QUOTE,
        wrapped = WRAPPED.as_str(),
    ))
});

/// A variable a program is run from: a call's first argument (`subprocess.run(cmd)`,
/// `os.execvp(prog, …)`), Ruby's `system cmd`, `Start-Process $exe`, a keyword argument
/// (`Popen(args=cmd)`), or a shell's or PowerShell's command (`$SHOT -x`, `& $exe`).
static RUN_VARIABLE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(
        concat!(
            r"(?m)(?:\b(?:{calls})\s*\(\s*\[?\s*\*?\s*\$?(?P<call>[A-Za-z_]\w*)",
            r"|\b(?:system|exec|execute|spawn)\s+\$?(?P<bare>[A-Za-z_]\w*)",
            r"|\b(?i:start-process|saps)\s+(?:-FilePath\s+)?\$(?P<process>[A-Za-z_]\w*)",
            r"|\b(?:args|argv|executable|cmd|command|program)\s*=\s*\[?\s*\$?(?P<keyword>[A-Za-z_]\w*)",
            r#"|(?:^|[;&|(`]|\$\()[ \t]*(?:&[ \t]*)?["']?\$\{{?(?P<shell>[A-Za-z_]\w*))"#,
        ),
        calls = RUN_CALLS,
    ))
    .expect("static regex")
});

/// A program from [`PROGRAMS`] (not `mss`) or [`PROGRAM_PREFIXES`] after `start`, written as a
/// command writes it: in lower case, or in any case with `.exe`. Captured as `program`.
fn program_after(start: &str) -> Regex {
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
        r#"(?m){start}(?P<program>(?:{names})(?:\.exe)?|(?i:(?:{names})\.exe))(?:$|[\s"'`;&|)])"#,
        names = names.join("|")
    ))
    .expect("static regex")
}

/// Rule C: the words in `text` that capture the screen, name the front app or window, list
/// windows or fake input, as the text writes them; `None` when there are none.
pub(super) fn code_controls_desktop(text: &str) -> Option<String> {
    interface_or_import(text).or_else(|| program_in(&PROGRAM_START, text))
}

/// Rule C for a dispatch argument whose name does not say it is code (`source`, `payload`,
/// `applescript`), asked when the text reads as code ([`read_value`]): an interface or an import,
/// then a program only where code starts it ([`PROGRAM_CALL`]) or from a variable the code runs
/// ([`program_run_from_variable`]).
pub(super) fn code_value_controls_desktop(text: &str) -> Option<String> {
    interface_or_import(text)
        .or_else(|| program_in(&PROGRAM_CALL, text))
        .or_else(|| program_run_from_variable(text))
}

/// A program the code puts in a variable ([`PROGRAM_ASSIGNED`]) and then runs from it
/// ([`RUN_VARIABLE`]), as the code writes the program.
fn program_run_from_variable(text: &str) -> Option<String> {
    let assigned: Vec<(&str, &str)> = PROGRAM_ASSIGNED
        .captures_iter(text)
        .filter_map(|caps| {
            let var = caps.name("var")?.as_str().trim_start_matches('$');
            Some((var, caps.name("program")?.as_str()))
        })
        .collect();
    if assigned.is_empty() {
        return None;
    }
    RUN_VARIABLE.captures_iter(text).find_map(|caps| {
        let used = ["call", "bare", "process", "keyword", "shell"]
            .iter()
            .find_map(|group| caps.name(group))?
            .as_str();
        assigned
            .iter()
            .find(|(var, _)| var.eq_ignore_ascii_case(used))
            .map(|(_, program)| program.to_string())
    })
}

/// Rule C's first two patterns: an interface's own name ([`CODE_API`]), then a desktop module
/// in an import statement ([`CODE_IMPORT`]).
fn interface_or_import(text: &str) -> Option<String> {
    if let Some(found) = CODE_API.find(text) {
        return Some(found.as_str().to_string());
    }
    CODE_IMPORT
        .captures(text)
        .and_then(|caps| caps.name("from").or_else(|| caps.name("import")))
        .map(|found| found.as_str().to_string())
}

/// The program `pattern` finds in `text`, as the text writes it.
fn program_in(pattern: &Regex, text: &str) -> Option<String> {
    pattern
        .captures(text)
        .and_then(|caps| caps.name("program"))
        .map(|found| found.as_str().to_string())
}

/// How a statement starts in the languages a tool runs code in, where a sentence does not start
/// (keywords in lower case, as code writes them, so "If", "For" and "Return" open sentences):
///
/// * a docstring; an include or a whole import (`import pyautogui`, `import os, mss`,
///   `import java.awt.Robot;`, `from PIL import ImageGrab`, `import (`, `import x from "y"`,
///   `require('robotjs')`, `use framework "AppKit"`, `using System;`, `package main`), so "import
///   pyautogui fails" is not one;
/// * a declaration (`const`, `let`, `var`, `def`, `function`, `class`, `export const`), a typed
///   one ending as a statement does (`Robot r = new Robot();`, `int n = 0;`), or one after a
///   modifier ending in `{`, `;` or `=>` (`public static void main(…) {`,
///   `static extern IntPtr GetForegroundWindow();`);
/// * a block or a statement: a Python one holds a colon (`try:`, `for _ in x:`,
///   `with open(p) as f:`, the colon ending the line), a C-family one a parenthesis or a brace
///   (`if (x) {`, `try {`), and `return x`, `raise E(…)`, `await f()`, `print "x"`, Ruby's and
///   Perl's `system "…"` (so "if possible: use it" and "return the value" are not code);
/// * a decorator, a notebook's magic (`%matplotlib`) and shell line (`!scrot`);
/// * AppleScript's `tell application`, `on run`, `do shell script`, `set x to`, `path to`,
///   `activate`, `delay`, `repeat`, `display dialog`, `end tell`. AppleScript ignores case, so
///   `tell application "…"`, `do shell script`, `set x to …`, `display dialog "…"` and `use
///   framework "…"` also count capitalized where the line has the script's shape (`Tell
///   application "System Events"`, `DO SHELL SCRIPT "…"`, `Set x to (…)`), and "Tell
///   application owners" and "Set this to true" stay sentences;
/// * VBScript's `Dim`, `Option Explicit`, `On Error`, `Sub` and `Function`, `WScript.`;
/// * a function that runs at once; a .NET type (`[System.Windows.Forms.SendKeys]::`);
/// * an assignment (`img = ImageGrab.grab()`, `x=1`, `$x=1`, `x <- 1`, `a, b = f()`,
///   `Set sh = …`), a call (`f(`, `a.b(`), or a method called with no parenthesis
///   (`Process.spawn "…"`, `Kernel.exec "…"`).
///
/// A line whose first call goes on as a sentence ("pyautogui.click() not working") is not one
/// ([`sentence_after_call`]). PowerShell's own starts are [`looks_like_powershell`]'s.
static CODE_START: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r#"^(?:"""|'''|#(?:include|import)\b|@import\b"#,
        r"|import\s+[\w.]+(?:\s+as\s+\w+)?(?:\s*,\s*[\w.]+(?:\s+as\s+\w+)?)*\s*(?:;|#|//|\\[nr]|$)",
        r"|import\s+static\s+[\w.*]+\s*;|import\s+[\w.]+\.\*\s*(?:;|$)|import\s*[{(]|import\s+\*\s+as\s+[\w$]+",
        r#"|import\s+(?:type\s+)?[\w$]+\s*(?:,\s*(?:\{[^}\n]*\}|\*\s+as\s+[\w$]+)\s*)?from\s*["']|import\s+(?:[\w.]+\s+)?["']"#,
        r"|from\s+[\w.]+\s+import\b",
        r#"|require(?:_relative)?\s*[(\s]\s*["']|use\s+(?:framework|scripting\s+additions|AppleScript)\b|use\s+[\w:]+\s*;"#,
        r"|using\s+[\w.]+\s*;|package\s+\w+\s*$|new\s+[\w.]+\s*\(",
        r"|(?:const|let|var)\s+[^=\n]+=|(?:async\s+)?(?:def|func|function|fn|class)\s+\w+\s*[(:{<]",
        r"|export\s+(?:default|const|let|var|function|class|async|type|interface|enum)\b|export\s*[{*]",
        r"|(?:if|elif|else|for|while|try|except|finally|with|match|case)\b[^\n]*:\s*(?:#[^\n]*)?$",
        r"|(?:if|for|while|switch|catch|foreach)\s*\(|(?:try|else|finally|do)\s*\{",
        r#"|(?:return|raise|throw|yield|await|assert)(?:\s*$|\s*[;(\[{"'`]|\s+[\w$.]+\s*(?:[;(\[.,]|$))"#,
        r"|throw\s+new\b|async\s+(?:def|function|with|for)\b",
        r#"|(?:print|puts|say|system|exec|spawn)\s+["'$`]"#,
        r"|@[\w.]+\s*(?:\(|$)|%%?[A-Za-z]\w*|![A-Za-z./~]",
        r"|tell\s+(?:application|app|process)\b|on\s+run\b|do\s+shell\s+script\b|set\s+\w+\s+to\b|path\s+to\s",
        r"|activate\s*$|delay\s+[\d.]|repeat\s*(?:$|\d|with\s+\w+\s+(?:from|in)\b|while\b|until\b)|display\s+(?:dialog|notification|alert)\b|end\s+(?:tell|if|repeat|try|run)\b",
        r#"|(?i:tell\s+(?:application|app|process)\s+(?:id\s+)?["']|do\s+shell\s+script\s+(?:["'(]|[A-Za-z_]\w*\s*(?:&|$)))"#,
        r#"|(?i:set\s+[A-Za-z_]\w*\s+to\s+(?:["'][^\n]*["']\s*$|[({]|\d[\d.]*\s*$|path\s+to\b|do\s+shell\s+script\b|(?:name|id|value|title|bounds|position|contents)\s+of\b"#,
        r#"|(?:first|last|every|front|frontmost)\s+(?:\w+\s+){1,2}(?:of|whose|where)\b|current\s+(?:date|application)\b|(?:application|app)\s+["']))"#,
        r#"|(?i:display\s+(?:dialog|notification|alert)\s+["']|use\s+(?:framework\s+["']|scripting\s+additions\s*$|AppleScript\s+version\s+["']))"#,
        r"|Dim\s+\w+\s*(?:,|As\b|\(|$)|Option\s+Explicit\b|On\s+Error\s+(?:Resume|GoTo)\b|(?:Sub|Function)\s+\w+\s*\(|WScript\.\w+",
        r"|\((?:async\s*)?(?:function\b|\([^)\n]*\)\s*=>|lambda\b)|(?:\[[\w.]+\])+::",
        r"|(?:(?:public|private|protected|internal|static|final|abstract|extern|unsafe|override|virtual|sealed|partial|readonly|synchronized|volatile)\s+)+(?:[\w.<>\[\],?*&]+\s+)*[A-Za-z_]\w*\s*(?:\([^\n]*\)[^\n]*)?(?:\{|;|=>|=[^=][^\n]*;)\s*(?://[^\n]*)?$",
        r"|(?:[A-Z][\w.]*|int|long|short|char|byte|bool|boolean|float|double|string|object|void|auto|dynamic|decimal|uint|ulong|ushort|sbyte|size_t|u?int\d+_t)(?:<[^>\n]*>)?(?:\[\s*\])*[*&?]?\s+[*&]?[A-Za-z_]\w*\s*(?:=[^=][^\n]*)?;\s*(?://[^\n]*)?$",
        r"|(?:(?:Set|Dim|my|our|local)\s+)?\$?[A-Za-z_][\w.]*(?:\[[^\]\n]*\])?(?:\s*,\s*\$?[A-Za-z_][\w.]*)*\s*(?:<-|:?=|[-+*/%&|^]=)[^=]",
        r"|[A-Za-z_$][\w$]*(?:\.[A-Za-z_$][\w$]*)*\(|[A-Za-z_]\w*(?:\.[A-Za-z_]\w*)+[!?]?\s+[\x22'`:]",
        r")",
    ))
    .expect("static regex")
});

/// Control words a parenthesis follows that make no call (`if(x) f();`, `while(…)`).
const CONTROL_WORDS: &[&str] = &[
    "if", "elif", "for", "foreach", "while", "switch", "catch", "return", "with", "until",
    "unless", "and", "or", "not", "in", "is", "sizeof", "typeof",
];

/// Words code writes after a call on its line (`f() if x else y`, `system("x") or die`,
/// `open(p) as f`, `x() is not None`), which a sentence's words are not.
const CODE_WORDS: &[&str] = &[
    "and",
    "or",
    "not",
    "if",
    "else",
    "elif",
    "for",
    "in",
    "is",
    "as",
    "unless",
    "until",
    "while",
    "rescue",
    "raise",
    "then",
    "do",
    "end",
    "from",
    "with",
    "where",
    "new",
    "await",
    "async",
    "yield",
    "return",
    "lambda",
    "typeof",
    "instanceof",
    "throws",
    "const",
    "override",
    "final",
    "noexcept",
    "mut",
    "none",
    "null",
    "nil",
    "true",
    "false",
    "self",
    "this",
];

/// What follows the first call on a line ([`call_tail`]).
enum CallTail<'a> {
    /// The call closes on the line: the text after its parenthesis.
    Closed(&'a str),
    /// The call's parenthesis does not close on the line.
    Open,
}

/// Whether `line`'s first call goes on as a sentence ("pyautogui.click() not working on macOS",
/// "f() is blocked, what else can we do?") or opens and never closes ("pyautogui.click(" as a
/// search) when no later line could close it. A line that reads as code by its start
/// ([`CODE_START`]) is not code then: a search, a message or a question that opens with a call
/// is prose.
fn sentence_after_call(line: &str, more_lines: bool) -> bool {
    match call_tail(line) {
        Some(CallTail::Closed(tail)) => sentence_follows(tail),
        Some(CallTail::Open) => !more_lines,
        None => BARE_CALL.find(line).is_some_and(|call| {
            // A method called with no parenthesis (`Kernel.exec "scrot"`): what follows its
            // first argument, as after a call ("Node.js 'robotjs' does not build" is a sentence).
            let tokens = tail_tokens(line.split_at(call.end()).1);
            tokens.get(1..).is_some_and(sentence_in)
        }),
    }
}

/// A method called with no parenthesis at the start of a line, to its first argument
/// (`Process.spawn `, `Kernel.exec `).
static BARE_CALL: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[A-Za-z_]\w*(?:\.[A-Za-z_]\w*)+[!?]?\s+").expect("static regex"));

/// The first call on `line` outside strings and comments: a name directly before `(` that is not
/// a control word ([`CONTROL_WORDS`]), and what follows its closing parenthesis.
fn call_tail(line: &str) -> Option<CallTail<'_>> {
    let bytes = line.as_bytes();
    let mut quote: Option<u8> = None;
    let mut k = 0;
    while let Some(&b) = bytes.get(k) {
        if let Some(open) = quote {
            if b == b'\\' {
                k += 2;
                continue;
            }
            if b == open {
                quote = None;
            }
            k += 1;
            continue;
        }
        let after_blank = k == 0 || bytes[k - 1].is_ascii_whitespace();
        match b {
            b'"' | b'\'' | b'`' => quote = Some(b),
            b'#' if after_blank => return None,
            b'/' if after_blank && bytes.get(k + 1) == Some(&b'/') => return None,
            b'(' => {
                let before = line.get(..k).unwrap_or_default();
                let name = before
                    .rsplit(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '.')))
                    .next()
                    .unwrap_or_default();
                let last = name.rsplit('.').next().unwrap_or_default();
                let named =
                    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_' || c == '$');
                if named && !last.is_empty() && !CONTROL_WORDS.contains(&last) {
                    return Some(match closing_paren(line, k) {
                        Some(end) => CallTail::Closed(line.get(end + 1..).unwrap_or_default()),
                        None => CallTail::Open,
                    });
                }
            }
            _ => {}
        }
        k += 1;
    }
    None
}

/// Where the parenthesis that opens at byte `open` closes, strings skipped.
fn closing_paren(line: &str, open: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut k = open;
    while let Some(&b) = bytes.get(k) {
        if let Some(q) = quote {
            if b == b'\\' {
                k += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' | b'`' => quote = Some(b),
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(k);
                    }
                }
                _ => {}
            }
        }
        k += 1;
    }
    None
}

/// A word (and whether a blank came before it), a punctuation mark, or anything else (a string,
/// a number) after a call.
#[derive(Clone, Copy)]
enum Token<'a> {
    Word(&'a str, bool),
    Mark(char),
    Other,
}

/// The tokens of `tail`, to a comment (`#`, `//`, `/*`, `(*`, `<#`, or `--` on its own). A word
/// may hold an apostrophe ("doesn't").
fn tail_tokens(tail: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut rest = tail;
    let mut blank = true;
    while let Some(c) = rest.chars().next() {
        if c.is_whitespace() {
            blank = true;
            rest = rest.split_at(c.len_utf8()).1;
            continue;
        }
        let dashes = rest.starts_with("--")
            && blank
            && rest
                .get(2..)
                .is_some_and(|after| after.is_empty() || after.starts_with(char::is_whitespace));
        if c == '#'
            || dashes
            || ["//", "/*", "(*", "<#"]
                .iter()
                .any(|open| rest.starts_with(open))
        {
            break;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let end = rest
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '\''))
                .unwrap_or(rest.len());
            let (word, after) = rest.split_at(end);
            tokens.push(Token::Word(word, blank));
            rest = after;
        } else if matches!(c, '"' | '\'' | '`') {
            let mut escaped = false;
            let end = rest
                .char_indices()
                .skip(1)
                .find(|&(_, ch)| {
                    let closes = ch == c && !escaped;
                    escaped = ch == '\\' && !escaped;
                    closes
                })
                .map_or(rest.len(), |(at, ch)| at + ch.len_utf8());
            tokens.push(Token::Other);
            rest = rest.split_at(end).1;
        } else if c.is_ascii_digit() {
            let end = rest
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '.' || ch == '_'))
                .unwrap_or(rest.len());
            tokens.push(Token::Other);
            rest = rest.split_at(end).1;
        } else {
            tokens.push(Token::Mark(c));
            rest = rest.split_at(c.len_utf8()).1;
        }
        blank = false;
    }
    tokens
}

/// Whether the text after a call goes on as a sentence: it starts with a word code does not
/// write there ("not working", "returns what?", "permission error"), or two such words stand
/// side by side ("is blocked, what else can we do?"). A word glued to a dash is an option
/// (`-ErrorAction Stop`), and a tail that opens a block (`func f() error {`) is code.
fn sentence_follows(tail: &str) -> bool {
    let tail = tail.trim();
    if tail.is_empty() || tail.ends_with('{') {
        return false;
    }
    sentence_in(&tail_tokens(tail))
}

/// [`sentence_follows`] over tokens.
fn sentence_in(tokens: &[Token<'_>]) -> bool {
    if matches!(tokens.last(), Some(Token::Mark('{'))) {
        return false;
    }
    let plain: Vec<bool> = tokens
        .iter()
        .enumerate()
        .map(|(k, token)| {
            let Token::Word(word, blank) = *token else {
                return false;
            };
            let previous = k.checked_sub(1).and_then(|at| tokens.get(at)).copied();
            if !blank && matches!(previous, Some(Token::Mark('-'))) {
                return false;
            }
            let lower = word.to_ascii_lowercase();
            if lower == "not" {
                // `not in`, or `and not x`, `(not x)`, `= not x`; not "- not working".
                let next_in = matches!(tokens.get(k + 1), Some(Token::Word(next, _)) if next.eq_ignore_ascii_case("in"));
                let after_code = match previous {
                    Some(Token::Word(before, _)) => {
                        CODE_WORDS.contains(&before.to_ascii_lowercase().as_str())
                    }
                    Some(Token::Mark(mark)) => "([,=:{!".contains(mark),
                    _ => false,
                };
                return !(next_in || after_code);
            }
            !CODE_WORDS.contains(&lower.as_str())
        })
        .collect();
    plain.first() == Some(&true) || plain.windows(2).any(|pair| pair[0] && pair[1])
}

/// How a line of a shell script starts, in shapes a sentence does not take: `set -e`, a shell
/// builtin with a shell's argument (`cd src`, `echo "$x"`, `export X=1`, `source ./env.sh`,
/// `sudo …`), `if [`, a loop with `; do`, a variable set for a command (`X=1 make`, not Python's
/// `x=f(a, b)`), batch's `@echo off`, or a code reader handed its code inline (`osascript -e '…'`,
/// `python3 -c "…"`, `pwsh -Command "…"`). "cd into the repo", "export the table" and a bare
/// `done` are not, nor is a bare `scrot a.png`: it cannot be told from a search for the tool or a
/// list of packages, so it is not read as a script here.
static SHELL_START: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"^(?:set\s+(?:[-+][A-Za-z]+|-o\s)|cd\s*$|cd\s+\S+\s*(?:&&|\|\||;|$)",
        r#"|echo\s+(?:["'$-]|\S+\s*(?:[>|;&]|$))|printf\s+["'%]|export\s+[A-Za-z_]\w*(?:=|\s*$)"#,
        r#"|(?:source|\.)\s+["'$~./]|unset\s+[A-Za-z_]\w*\s*$|(?:trap|eval)\s+["'$]|exec\s+(?:["'$]|\d*[<>])"#,
        r"|sudo\s+\S|pushd\s+\S|popd\s*$|(?:if|while|until)\s+(?:\[|!\s|test\s)",
        r#"|(?:for|while|until)\s[^\n]*;\s*do\b|case\s+["']?\$\S*\s+in\s*$"#,
        r#"|[A-Za-z_]\w*=[^\s()\[\]{}'"]*\s+[A-Za-z_./~]|@echo\s+off\b"#,
        r"|(?:[\w./~-]*/)?(?:osascript|osacompile|python[\d.]*|py|pypy3?|node|nodejs|deno|bun|ruby|perl|php|lua|luajit|julia|rscript|pwsh|powershell|swift|cscript|wscript)(?:\.exe)?",
        r#"\s+(?:-\S+\s+(?:[A-Za-z]\w*\s+)?)*?(?:-e|-c|-E|-r|--eval|-(?i:command))\s+["'])"#,
    ))
    .expect("static regex")
});

/// A line in lower case that joins commands with `&&` or `||`, redirects its errors (`2>&1`) or
/// substitutes a command (`$(`), or whose first word takes an option and is then followed by `; `
/// or a redirect (`mkdir -p out; …`, `grep -n x a > b`): a shell script's line, when the line does
/// not already read as code (Python's `a = b || c` does). Not a `|` (a table row) or a `;` in a
/// sentence ("run it; xdotool failed").
static SHELL_JOINS: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"^[a-z_./~][\w./~-]*\s(?:[^\n]*(?:&&|\|\||2>&1|\$\()",
        r"|\s*-{1,2}[A-Za-z][^\n]*(?:;\s|\s>>?\s*\S))",
    ))
    .expect("static regex")
});

/// How prose starts: a list item, a quote, a fence, a table row, or a capitalized word followed
/// by another ("Take a screenshot", "I tried", "Steps: 1"). A lone word ("Note", "Steps:") is
/// passed over like a heading, so a later line decides.
static PROSE_START: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"^(?:[-*+\x{2022}]\s+\S|\d+[.)]\s+\S|>|```|~~~|\|",
        r"|[A-Z][A-Za-z']*[,:;.!?]?\s+\S)",
    ))
    .expect("static regex")
});

/// How a comment line starts, and how a block comment starts and ends: skipped when looking for
/// a value's statements (`# take a screenshot`, AppleScript's `--` and `(* *)`). Not `*`, which
/// starts a list item in prose; a block comment's inner lines are skipped anyway.
const LINE_COMMENTS: &[&str] = &["#", "//", "--"];
const BLOCK_COMMENTS: &[(&str, &str)] =
    &[("/*", "*/"), ("(*", "*)"), ("<#", "#>"), ("<!--", "-->")];

/// The shells a `#!` line can name.
const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "ksh", "dash", "ash", "mksh", "fish", "csh", "tcsh", "busybox",
];

/// How a dispatch argument under a name that says neither code nor text reads ([`read_value`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct ValueReading {
    /// Some line starts a statement: read by Rule C ([`code_value_controls_desktop`]).
    pub(super) code: bool,
    /// Some line starts a shell script's line: read as the command it is.
    pub(super) shell: bool,
}

/// How `text` reads: as code, as a shell script, both, or neither. A `#!` first line decides it
/// (a shell's is a script, any other interpreter's is code). Otherwise the lines are read in
/// order, blank lines and comments skipped: a line that starts a statement ([`CODE_START`], or a
/// PowerShell line) makes it code, one that starts a shell script's line ([`SHELL_START`]) makes
/// it a script ([`SHELL_JOINS`] only on a line that is not code), and a line that is neither is
/// passed over (`x`, `}`, `scrot a.png`, a lone word, a call that goes on as a sentence). Text
/// whose first line that decides anything is prose ([`PROSE_START`]) is neither, whatever it says
/// further on: code a tool runs starts as code, and a message, a note or a Markdown body starts as
/// prose.
pub(super) fn read_value(text: &str) -> ValueReading {
    let mut reading = ValueReading::default();
    let mut in_block: Option<&str> = None;
    let mut first = true;
    let lines: Vec<&str> = text.lines().collect();
    let last = lines.iter().rposition(|line| !line.trim().is_empty());
    for (at, line) in lines.iter().enumerate() {
        let line = line.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        if let Some(end) = in_block {
            if line.contains(end) {
                in_block = None;
            }
            continue;
        }
        if line.is_empty() {
            continue;
        }
        if std::mem::take(&mut first) {
            if let Some(interpreter) = line.strip_prefix("#!") {
                let shell = shebang_runs_a_shell(interpreter);
                return ValueReading {
                    code: !shell,
                    shell,
                };
            }
        }
        let more_lines = last.is_some_and(|last| at < last);
        let code = CODE_START.is_match(line) && !sentence_after_call(line, more_lines);
        let shell = SHELL_START.is_match(line) || (!code && SHELL_JOINS.is_match(line));
        if code || shell {
            reading.code |= code;
            reading.shell |= shell;
            continue;
        }
        if let Some((rest, end)) = BLOCK_COMMENTS
            .iter()
            .find_map(|&(start, end)| line.strip_prefix(start).map(|rest| (rest, end)))
        {
            if !rest.contains(end) {
                in_block = Some(end);
            }
            continue;
        }
        if LINE_COMMENTS.iter().any(|start| line.starts_with(start)) {
            continue;
        }
        if reading == ValueReading::default() && PROSE_START.is_match(line) {
            return reading;
        }
        if looks_like_powershell(line) {
            reading.code = true;
        }
    }
    reading
}

/// What cmd or PowerShell writes and a POSIX shell does not: a batch file's own lines
/// (`@echo off`, `setlocal`, `rem`), a cmd variable (`%USERPROFILE%`), PowerShell's `$env:`, and a
/// path written with `\` from a drive (`C:\tools`), from the current folder (`.\tools`,
/// `..\bin`) or from a server (`\\server\share`). With [`looks_like_powershell`], a sign that
/// cmd or PowerShell may run the text, which read `\` as a path separator.
static WINDOWS_SHELL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"(?im)^\s*@?(?:echo\s+off\b|setlocal\b|endlocal\b|rem(?:\s|$))",
        r"|%[A-Za-z_]\w+%|\$env:|\b[A-Za-z]:\\",
        r#"|(?:^|[\s"'=(])(?:\.{1,2}\\[\w$%-]|\\\\[\w.-]+\\)"#,
    ))
    .expect("static regex")
});

/// Whether a value that reads as a shell script ([`read_value`]) is a POSIX shell's script,
/// which every shell that runs it reads the same way on every OS: `\` is an escape, and a line
/// ending in `\` is joined to the next. It is when its first line that is not blank is a `#!`
/// line naming a shell (every shell one can name reads `\` that way) and nothing in it is what
/// cmd or PowerShell writes ([`WINDOWS_SHELL`], [`looks_like_powershell`]). Text with no `#!`
/// line is not, whatever its lines look like: nothing in it says which shell runs it, and cmd,
/// and PowerShell by default, go on to the next line after one they cannot run (`set -e`,
/// `export X=1`), so `cd \` then `nircmd …` runs nircmd there. Anything that is not may be run by
/// cmd or PowerShell, which read `\` as a path separator, so a Windows host reads it both ways
/// (fail closed).
pub(super) fn is_posix_script(text: &str) -> bool {
    let first = text
        .lines()
        .map(|line| line.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}'))
        .find(|line| !line.is_empty());
    first
        .and_then(|line| line.strip_prefix("#!"))
        .is_some_and(shebang_runs_a_shell)
        && !WINDOWS_SHELL.is_match(text)
        && !looks_like_powershell(text)
}

/// Whether a `#!` line (after the `#!`) runs a shell: its program, or `env`'s first word that is
/// not an option or a variable (`#!/usr/bin/env -S bash -e`).
fn shebang_runs_a_shell(interpreter: &str) -> bool {
    let mut words = interpreter.split_whitespace();
    let mut program = words.next().map(bare_name).unwrap_or_default();
    if program == "env" {
        program = words
            .find(|word| !word.starts_with('-') && !word.contains('='))
            .map(bare_name)
            .unwrap_or_default();
    }
    SHELLS.contains(&program.as_str())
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

/// A dispatch argument whose value is text a tool writes into a file or types, never runs:
/// `file_text` and the editor's `new_str` and `old_str`, a write's `content`, and the `text` and
/// `value` Copilot types or sets (A26). Writing a script is not running it (A27), so these are
/// not judged as code. Biorouter's own figure scripts are moved under `text` before the scan, so
/// they are read as text too. Every other name is judged by what it says
/// ([`read_value`]). The names are matched whole, in any case.
pub(super) fn is_text_key(key: &str) -> bool {
    [
        "text",
        "file_text",
        "content",
        "value",
        "new_str",
        "old_str",
    ]
    .iter()
    .any(|name| key.eq_ignore_ascii_case(name))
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
    fn text_keys() {
        for key in [
            "text",
            "Text",
            "file_text",
            "content",
            "value",
            "new_str",
            "old_str",
        ] {
            assert!(is_text_key(key), "{key}");
        }
        for key in [
            "source",
            "payload",
            "context",
            "text_code",
            "contents",
            "values",
            "body",
        ] {
            assert!(!is_text_key(key), "{key}");
        }
    }

    #[test]
    fn values_that_read_as_code() {
        let reads_as = |text: &str| {
            let reading = read_value(text);
            (reading.code, reading.shell)
        };
        for text in [
            "import os",
            "from PIL import ImageGrab",
            "#!/usr/bin/env python3\nimport os",
            "# take a picture\n\n// and another\nx = 1",
            "/* a header\n   comment */\nconst a = 1;",
            "(* AppleScript *)\ntell application \"Music\" to pause",
            "-- a note\nset x to 1",
            "\u{feff}print(1)",
            "  os.system('ls')",
            "tell app \"Finder\" to quit",
            "on run argv",
            "path to desktop",
            "do shell script \"ls\"",
            "use framework \"AppKit\"",
            "use strict;",
            "using System;",
            "package main",
            "require 'robotjs'",
            "const { exec } = require('child_process')",
            "let x = 1",
            "def shot():",
            "async function main() {",
            "fn main() {",
            "class Shot:",
            "(() => { })()",
            "[System.Windows.Forms.SendKeys]::SendWait('a')",
            "[void][Reflection.Assembly]::LoadWithPartialName('x')",
            "img = ImageGrab.grab()",
            "$g = New-Object x",
            "Set sh = CreateObject(\"WScript.Shell\")",
            "x := 1",
            "new java.awt.Robot()",
            "Get-Process | Select-Object Name",
            "\"\"\"Docstring.\"\"\"",
            // First lines that start no statement the list knew (the review's rows).
            "x=1",
            "for _ in [0]:",
            "if True:",
            "try:",
            "with open(\"a\") as f:",
            "while True:",
            "if (x) {",
            "export const a = 1",
            "await import(\"robotjs\")",
            "$x=1",
            "print \"x\"",
            "system \"ls\"",
            "@app.route('/')",
            "%matplotlib inline",
            "!pip install numpy",
            "x <- 1",
            "a, b = f()",
            "Dim sh",
            "On Error Resume Next",
            "delay 1",
            "activate",
            // A line that starts nothing is passed over, and a later one decides.
            "}\nimport os",
            "x\nimport os",
            "#!/usr/bin/osascript\nactivate",
            // The third review's rows: AppleScript in any case, a typed declaration, a lone word
            // before the code, a method called with no parenthesis, whole imports.
            "Tell application \"Finder\" to quit",
            "TELL APP \"Finder\" TO QUIT",
            "Do shell script \"ls\"",
            "Set x to (path to me)",
            "SET w TO first window of process \"Finder\"",
            "Display dialog \"x\"",
            "Robot r = new Robot();",
            "List<String> xs = new ArrayList<>();",
            "int n = 0;",
            "public static void main(String[] args) throws Exception {",
            "static extern IntPtr GetForegroundWindow();",
            "Note\nimport os",
            "Kernel.exec \"ls\"",
            "import os\\nx = 1",
            "import java.awt.Robot;",
            "import React from 'react'",
            "import { exec } from 'child_process'",
            // A call followed by what code writes after it.
            "f() if x else y",
            "with open(p) as f:",
            "def f() -> None:",
            "func shot() error {",
            "system(\"x\") or die \"y\";",
            "$g.CopyFromScreen(0, 0) | Out-Null",
            "x = f() is not None",
            "y = f() and not g()",
            "$p = Get-Thing(1) -ErrorAction Stop",
            "subprocess.run(\n  ['ls'])",
            // A comment after a call is not a sentence, `--` on its own included (Lua, SQL,
            // AppleScript), so prose that writes ` -- ` as a dash after a call reads as code.
            "f() # take a screenshot",
            "f() -- take a screenshot",
            "f(); /* take a screenshot */",
        ] {
            assert!(reads_as(text).0, "{text:?}");
        }
        for text in [
            "#!/bin/bash\nscrot a.png",
            "#!/usr/bin/env -S bash -e\nscrot a.png",
            "#! /bin/sh\nx",
            "set -e\nscrot a.png",
            "set -euo pipefail",
            "cd /tmp && scrot a.png",
            "mkdir -p out; scrot out/a.png",
            "echo hi",
            "export DISPLAY=:0",
            "for f in *.png; do echo $f; done",
            "if [ -f a ]; then echo a; fi",
            "@echo off",
            "screencapture -x s.png > /dev/null 2>&1",
            "X=1 make",
            // A code reader handed its code inline.
            "osascript -e 'display notification \"x\"'",
            "/usr/bin/osascript -l JavaScript -e 'x'",
            "python3 -c 'print(1)'",
            "pwsh -Command \"Get-Date\"",
        ] {
            assert!(reads_as(text).1, "{text:?}");
        }
        assert_eq!(reads_as("#!/bin/bash\nimport pyautogui"), (false, true));
        assert_eq!(reads_as("set -e\nrg -n pyautogui src/"), (false, true));
        // A line that reads as code is not also a shell line for its operators or its `=`.
        assert_eq!(reads_as("a = b | c"), (true, false));
        assert_eq!(reads_as("if a > b:"), (true, false));
        assert_eq!(reads_as("x=f(a, b)"), (true, false));
        assert_eq!(reads_as("x=[1, 2]"), (true, false));
        for text in [
            "",
            "pyautogui",
            "Take a screenshot of the figure.",
            "I tried screencapture -x first.",
            "He said: tell application \"System Events\" to keystroke \"v\"",
            "Steps:\n1. Run pyautogui.click(1, 1).",
            "* Take a screenshot\n* then pyautogui.click(1, 1)",
            "# Notes\n\nUse pyautogui.click(1, 1) in a terminal.",
            "## Repro\n\n```python\nimport pyautogui\n```",
            "Here is the fix:\n\nimport pyautogui\npyautogui.click()",
            "# just a comment",
            "/* only a comment */",
            "3.12",
            "a + b",
            "https://example.org/x.csv",
            "Set the value to 3",
            "Let me know if this works.",
            "If you can, run it: pyautogui.click(1, 1)",
            "tell me about System Events",
            // A bare command line, a search and a list of packages read alike, so none of them
            // is read as a script: over-block 1 is not carried to every argument.
            "screencapture -x s.png",
            "scrot a.png",
            "xdotool key ctrl+c not working on wayland",
            "xdotool scrot maim",
            "xdotool\nscrot\nmaim",
            // Lower-case notes in the shapes a builtin, a keyword or a block start can take.
            "run it; xdotool failed",
            "tool | purpose\nxdotool | fakes keys",
            "p > 0.05 for every arm; see the table",
            "done",
            "else",
            "for example in the table",
            "source of truth is .env",
            "export the table to csv",
            "echo the value back",
            "cd into the repo",
            "if possible: use pyautogui",
            "return the value of pyautogui.size()",
            "repeat the run with pyautogui",
            // A call, an assignment or an import that goes on as a sentence, a call that never
            // closes, and sentences that open with an AppleScript word.
            "pyautogui.click(1, 1) not working",
            "pyautogui.screenshot() permission error",
            "import pyautogui fails",
            "pyautogui.click(",
            "x = f() returned None; why?",
            "f() is blocked, what else can we do?",
            "f() - not working",
            "Set this to true",
            "Tell application owners",
            "Do shell scripts run here?",
            "Activate the license",
            "Activate",
            "Note",
            "Node.js 'robotjs' does not build",
            "partial results (pyautogui.click) are flaky.",
            "Let x = pyautogui.size()",
            "Set focus to first field and click",
        ] {
            assert_eq!(reads_as(text), (false, false), "{text:?}");
        }
    }

    #[test]
    fn values_judged_by_what_they_say() {
        let judged = |text: &str| {
            read_value(text)
                .code
                .then(|| code_value_controls_desktop(text))
                .flatten()
        };
        for (text, words) in [
            ("import pyautogui", "pyautogui"),
            ("import os, mss", "import os, mss"),
            (
                "x = 1\nsubprocess.run(['screencapture', '-x', 's.png'])",
                "screencapture",
            ),
            (
                "x = 1\nsubprocess.run([\"/usr/sbin/screencapture\"])",
                "screencapture",
            ),
            ("os.system('xdotool key a')", "xdotool"),
            ("os.system(\"sleep 1; scrot s.png\")", "scrot"),
            ("exec.Command(\"grim\", \"s.png\")", "grim"),
            (
                "do shell script \"/usr/sbin/screencapture -x s.png\"",
                "screencapture",
            ),
            ("x = \"$(xdotool getactivewindow)\"", "xdotool"),
            ("cmd = \"/usr/bin/xdotool key a\"", "xdotool"),
            // A string's prefix, a call with no parenthesis, a keyword argument, `sh -c`.
            (
                "subprocess.run(f'screencapture {p}', shell=True)",
                "screencapture",
            ),
            ("os.system(r'screencapture a.png')", "screencapture"),
            (
                "system \"screencapture\", \"-x\", \"s.png\"",
                "screencapture",
            ),
            (
                "subprocess.Popen(executable='scrot', args=['a.png'])",
                "scrot",
            ),
            ("subprocess.run(['sh', '-c', 'xdotool key a'])", "xdotool"),
            ("os.system(\"bash -lc 'grim a.png'\")", "grim"),
            ("const opts = {command: 'maim'}", "maim"),
            (
                "Start-Process nircmd -ArgumentList 'savescreenshot s.png'",
                "nircmd",
            ),
            ("%matplotlib inline\n!scrot a.png", "scrot"),
            // A program in a variable the code runs.
            (
                "cmd = ['screencapture', '-x', '/tmp/s.png']\nsubprocess.run(cmd)",
                "screencapture",
            ),
            (
                "SCREENCAPTURE=/usr/sbin/screencapture\nsubprocess.run([SCREENCAPTURE])",
                "screencapture",
            ),
            (
                "$exe = 'nircmd.exe'\n& $exe savescreenshot s.png",
                "nircmd.exe",
            ),
            (
                "prog = \"xdotool\"\nos.execvp(prog, [prog, \"key\", \"a\"])",
                "xdotool",
            ),
            // The third review: behind a wrapper, in a triple quote, a call the list lacked, a
            // call with no parenthesis, a script in capitals, a quote escaped twice.
            (
                "subprocess.check_output(['/usr/bin/env', 'scrot', 'a.png'])",
                "scrot",
            ),
            ("subprocess.run(['nice', '-n', '10', 'scrot'])", "scrot"),
            ("os.system('timeout 5 scrot a.png')", "scrot"),
            (
                "os.system(\"\"\"screencapture a.png\"\"\")",
                "screencapture",
            ),
            ("os.execute('screencapture a.png')", "screencapture"),
            ("system2(\"scrot\", \"a.png\")", "scrot"),
            ("Process.spawn \"screencapture -x a.png\"", "screencapture"),
            ("Kernel.exec \"scrot a.png\"", "scrot"),
            (
                "os.execute(\"screencapture a.png\") -- take a screenshot",
                "screencapture",
            ),
            ("pyautogui.press('a'); /* press the key a */", "pyautogui"),
            ("shell_exec('scrot a.png');", "scrot"),
            (
                "DO SHELL SCRIPT \"screencapture -x a.png\"",
                "screencapture",
            ),
            ("cmd = ['nice', 'scrot']\nsubprocess.run(cmd)", "scrot"),
            (
                "os.system('osascript -e \"tell app \\\\\"System Events\\\\\" to key code 9\"')",
                "\"System Events\\\\\"",
            ),
        ] {
            assert_eq!(judged(text).as_deref(), Some(words), "{text:?}");
        }
        for text in [
            // Prose is not judged, whatever it names.
            "You could use pyautogui.",
            "Run screencapture -x s.png in a terminal.",
            // Code that names a program only as a plain word (over-blocks 1 and 2 stay where
            // they were: the line start and a plain quoted word are code keys' only).
            "print('grim reaper')",
            "labels = ['grim', 'maim', 'spectacle']",
            "labels = ['grim', 'maim']\nprint(len(labels))",
            "TOOLS = '''\nxdotool\nscrot\n'''",
            "x = 1\nscrot s.png",
            "import numpy as np",
            "parser.add_argument('-c', '--config')",
            // A lookup, and wrappers and programs that are only labels.
            "os.system('command -v xdotool')",
            "labels = ['env', 'scrot']",
            "x = ['nice', 'scrot']\nprint(x)",
        ] {
            assert_eq!(judged(text), None, "{text:?}");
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
