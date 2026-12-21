//! The plot dry run (generic-plot.md 9.3): a plot's script, run with no page before its page is made, so the
//! model is told what was drawn and what went wrong, and a look is judged against the marks the script drew.
//!
//! The script is the model's own JavaScript, so it runs in a worker process, never in the daemon: Boa has no
//! memory limit (`s += s` thirty times is a gigabyte), and a busy loop would hold a daemon thread. The binary that
//! serves figures (`biorouterd`, or `biorouter` for a terminal chat) starts itself again as
//! `<exe> __br-figure-worker plot`, the pattern of the dictation worker:
//!
//! - stdin carries only the call's `data`; stdout gives `{drawn, receipt, problems, main, marks, counts}`, at most
//!   1 MiB, which the parent reads as untrusted text (`biorouter_mcp::autovisualiser::plot_runner`);
//! - the environment is cleared, and the worker has no file, network, process or environment access: Boa has none
//!   unless given, and the only host function is the one that runs the call's own script; `SandboxHooks` refuses
//!   `eval` and `Function` as it does for code execution;
//! - the parent kills it after 15 s (150 s in a debug build, whose Boa is unoptimised), and runs at most four at
//!   once; one loop is stopped after 3 million turns, which ends a busy loop in well under a second; memory is
//!   held to 768 MiB (Linux `RLIMIT_AS`; on macOS, which refuses that limit, a thread that reads the resident
//!   size every 50 ms; on Windows a job object).
//!
//! What the kit runs is the page's own code: `figure-core.mjs` and `plot.mjs` in their plain forms, measured with
//! the font width table, plus a small `Intl.NumberFormat` for the options the core uses (Boa here is built with no
//! `Intl`). `tests/plot_cases.rs` holds every case of `plot-cases.json` equal to the page's receipts.
//!
//! A second role, `<exe> __br-figure-worker vega`, dry-runs a Vega-Lite or Vega spec with the same process, limits
//! and sandbox: stdin carries the spec, stdout gives `{drawn, receipt, problems, marks, counts, seen}`
//! (`plot_runner::VegaAnswer`). It loads what Boa lacks (`figure/vega/shims.js`), a small canvas for the label
//! transform, the vendored Vega, Vega-Lite (lowered to ES2020, which this Boa reads) and vega-interpreter, then
//! `figure/vega/dry.js`, which compiles the spec, parses it with no code made from strings, runs a headless view
//! and reads its scenegraph. The host runs promise jobs and the shims' timers until none is left.
//! `tests/vega_dry_run.rs` holds every case of `engine-cases.json` equal to Node's answers.

use std::cell::RefCell;
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use biorouter_mcp::autovisualiser::{self as figures, figure_libraries, plot_runner};
use boa_engine::object::builtins::JsFunction;
use boa_engine::property::PropertyDescriptor;
use boa_engine::{
    js_string, Context, JsError, JsNativeError, JsNativeErrorKind, JsObject, JsResult, JsString,
    JsValue, NativeFunction, Source,
};
use serde_json::{json, Value};

mod figure_preview;

use crate::agents::code_execution_extension::{
    SandboxHooks, MAX_JS_RECURSION, MAX_JS_STACK, TO_FIXED,
};

/// The first argument that makes this binary the worker. Not a subcommand, and never in `--help`.
pub const WORKER_MARKER: &str = "__br-figure-worker";

/// What the worker dry-runs, named by the argument after [`WORKER_MARKER`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// A plot's script (`plot`).
    Plot,
    /// A Vega-Lite or Vega spec (`vega`).
    Vega,
}

impl Role {
    const ALL: [Role; 2] = [Role::Plot, Role::Vega];

    /// The argument that names the role.
    pub fn arg(self) -> &'static str {
        match self {
            Role::Plot => "plot",
            Role::Vega => "vega",
        }
    }
}

/// The per-frame loop limit: ten times the most any case of `plot-cases.json` needs (`too-many-marks`, 301,056,
/// measured in the spike). The parent's kill at [`TIME_LIMIT`] is the time bound; this ends a busy loop sooner.
pub const MAX_LOOP_ITERATIONS: u64 = 3_010_560;
/// How long the parent waits for the script, both widths and the control probes: 15 s in the shipped app.
///
/// The contract's first number was 2 s, and it refused ordinary large plots. Measured by the gate
/// (`tests/plot_cases.rs`, release build, an M4 Max at a load average of 15): a 10,000 point scatter 2.0 s, a table
/// at the 256 KiB limit (28,000 rows) 5.0 s as points and 6.5 s as one line, 50,000 points made by the script (the
/// kit's mark limit) 6.2 s. 15 s leaves room for a slower or busier machine. It bounds only a script that stays
/// under the loop limit, such as a loop that calls a function with its own loop: `while (true) {}` is ended by the
/// loop limit in about 0.1 s.
///
/// A debug build (`just run-dev`, `cargo test`) runs Boa unoptimised and much slower: `plot-controls.json` takes
/// 144 ms in release and 2.7 s in debug, a 10,000 point scatter 2 s and 91 s. So it waits ten times as long: every
/// fixture and a 10,000 point plot draw there, and only the largest plots the shipped app draws may be refused.
pub const TIME_LIMIT: Duration = if cfg!(debug_assertions) {
    Duration::from_secs(150)
} else {
    Duration::from_secs(15)
};
/// How many workers run at once. A report of many plots, or several chats drawing at once, waits for a place rather
/// than starting a process of up to [`MEMORY_LIMIT`] for each plot. A wait for a place is not the script's time.
pub const WORKERS_AT_ONCE: usize = 4;
/// The memory the worker may hold.
pub const MEMORY_LIMIT: u64 = 768 * 1024 * 1024;
/// The longest answer the parent reads.
pub const MAX_ANSWER: usize = 1024 * 1024;
/// The longest input: a plot's whole stored source is at most 512 KiB.
const MAX_INPUT: usize = 2 * 1024 * 1024;
const MAX_PREVIEW_SVG: usize = 512 * 1024;
/// The look's mark list holds at most this many items a type (the kit's own `MARKS_UP_TO`).
const MARKS_UP_TO: usize = 5_000;
/// The worker's own thread: Windows pins the main thread at 1 MiB, and Boa calls through Rust for callbacks.
const WORKER_STACK: usize = 64 * 1024 * 1024;

/// How the worker ends, read by the parent. 0 answers on stdout; 2 and 65 are the dictation worker's meanings.
const EXIT_ROLE: i32 = 2;
const EXIT_INPUT: i32 = 65;
const EXIT_MEMORY: i32 = 71;
const EXIT_LOOP: i32 = 72;
const EXIT_DEPTH: i32 = 73;
const EXIT_STOPPED: i32 = 74;

/// What the model is told when the script ran past `limit`: "The script ran for 15 s and did not finish; nothing
/// was drawn."
pub fn timed_out(limit: Duration) -> String {
    format!(
        "The script ran for {} s and did not finish; nothing was drawn.",
        limit.as_secs().max(1)
    )
}
/// ... when it held more memory than the worker may.
pub const MEMORY: &str =
    "The script used more than 768 MiB of memory and was stopped; nothing was drawn.";
/// ... when one loop ran past the loop limit.
pub const LOOP: &str =
    "The script ran one loop more than 3 million times and was stopped; nothing was drawn.";
/// ... when it called functions too deeply.
pub const DEPTH: &str =
    "The script called functions too deeply and was stopped; nothing was drawn.";

/// The `Intl.NumberFormat` the figure core formats numbers with, for en-US decimals: grouping, fraction digits,
/// significant digits and compact notation. ICU rounds the shortest decimal that names the number (1.005 is 1.01
/// to two places), half away from zero, so this does the same on the digits of `String(x)`.
///
/// It is written for Boa's speed, since a figure of 10,000 points formats about eight numbers a point: plain string
/// steps in place of regular expressions and `BigInt` (Boa runs each of those a few microseconds), and each
/// formatter keeps what it wrote for up to 50,000 numbers, so a number formatted again costs one lookup. Zero is
/// never kept: a `Map` holds 0 and -0 as one key, and they print differently. In the gate's release runs that took
/// a 10,000 point scatter from 3.6 s to 2.0 s, and 50,000 points from 15.0 s (stopped by the clock) to 6.2 s.
const INTL: &str = r#"if (typeof Intl === 'undefined') {
  const ZERO = 48, NINE = 57, FIVE = 53;
  // `text` with the zeros at its end left off.
  const unpad = (text) => {
    let end = text.length;
    while (end > 0 && text.charCodeAt(end - 1) === ZERO) end--;
    return text.slice(0, end);
  };
  // A finite number above zero as its shortest digits: the value is 0.digits times ten to the point.
  const decimal = (x) => {
    const s = String(x), e = s.indexOf('e');
    const m = e < 0 ? s : s.slice(0, e), dot = m.indexOf('.');
    const whole = dot < 0 ? m : m.slice(0, dot);
    let digits = dot < 0 ? m : whole + m.slice(dot + 1), lead = 0;
    while (lead < digits.length && digits.charCodeAt(lead) === ZERO) lead++;
    const point = whole.length + (e < 0 ? 0 : Number(s.slice(e + 1))) - lead;
    digits = unpad(digits.slice(lead));
    return { digits: digits || '0', point };
  };
  // One more than the decimal `kept`, with as many digits, or one more digit when every digit was 9.
  const bump = (kept) => {
    let i = kept.length - 1;
    while (i >= 0 && kept.charCodeAt(i) === NINE) i--;
    if (i < 0) return '1' + '0'.repeat(kept.length);
    return kept.slice(0, i) + String.fromCharCode(kept.charCodeAt(i) + 1) + '0'.repeat(kept.length - 1 - i);
  };
  // The digits rounded to the first `keep` of them, half away from zero.
  const round = ({ digits, point }, keep) => {
    if (keep >= digits.length) return { digits, point };
    if (keep < 0) return { digits: '0', point: 1 };
    let kept = digits.slice(0, keep);
    if (digits.charCodeAt(keep) >= FIVE) {
      kept = bump(kept);
      if (kept.length > keep) point++;
    }
    kept = unpad(kept);
    return kept ? { digits: kept, point } : { digits: '0', point: 1 };
  };
  // Written out, with at least `places` digits after the point.
  const write = ({ digits, point }, places) => {
    if (digits === '0') return places ? '0.' + '0'.repeat(places) : '0';
    const whole = point <= 0 ? '0' : digits.slice(0, point).padEnd(point, '0');
    const part = (point < 0 ? '0'.repeat(-point) + digits : digits.slice(Math.max(point, 0))).padEnd(places, '0');
    return part ? `${whole}.${part}` : whole;
  };
  // A comma before each three digits from the right: 1234567 is 1,234,567.
  const group = (whole) => {
    let at = whole.length % 3 || 3, out = whole.slice(0, at);
    for (; at < whole.length; at += 3) out += ',' + whole.slice(at, at + 3);
    return out;
  };
  const WORDS = ['', 'K', 'M', 'B', 'T'];
  const KEPT = 50000;
  const read = (options) => {
    const o = options == null ? {} : Object(options);
    const count = (v, lo, hi) => {
      if (v === undefined) return undefined;
      const n = Number(v);
      if (!Number.isFinite(n) || n < lo || n > hi) throw new RangeError(`${v} is out of range`);
      return Math.floor(n);
    };
    const minS = count(o.minimumSignificantDigits, 1, 21),
      maxS = count(o.maximumSignificantDigits, 1, 21),
      minF = count(o.minimumFractionDigits, 0, 100),
      maxF = count(o.maximumFractionDigits, 0, 100);
    const short = o.notation === 'compact';
    // Commas once the whole part has this many digits: four, or five in compact notation (1234K).
    const from = o.useGrouping === false || o.useGrouping === 'false' ? Infinity : short ? 5 : 4;
    if (minS !== undefined || maxS !== undefined) {
      const lo = minS ?? 1, hi = maxS ?? 21;
      if (lo > hi) throw new RangeError('maximumSignificantDigits is out of range');
      return { short, from, places: (d) => round(d, hi), least: (d) => Math.max(0, lo - d.point) };
    }
    if (minF !== undefined || maxF !== undefined || !short) {
      const lo = minF ?? Math.min(0, maxF ?? 0), hi = maxF ?? Math.max(lo, 3);
      if (lo > hi) throw new RangeError('maximumFractionDigits is out of range');
      return { short, from, places: (d) => round(d, d.point + hi), least: () => lo };
    }
    // Compact's own rounding: two significant digits or none after the point, whichever keeps more.
    return { short, from, places: (d) => round(d, Math.max(d.point, 2)), least: () => 0 };
  };
  class NumberFormat {
    #f;
    #kept = new Map();
    constructor(locales, options) {
      this.#f = read(options);
    }
    format(value) {
      const x = Number(value);
      if (x === 0) return this.#write(x);
      const kept = this.#kept.get(x);
      if (kept !== undefined) return kept;
      const text = this.#write(x);
      if (this.#kept.size < KEPT) this.#kept.set(x, text);
      return text;
    }
    #write(x) {
      const f = this.#f;
      if (Number.isNaN(x)) return 'NaN';
      const sign = x < 0 || Object.is(x, -0) ? '-' : '';
      x = Math.abs(x);
      if (x === Infinity) return `${sign}∞`;
      const exact = x === 0 ? { digits: '0', point: 1 } : decimal(x);
      let k = 0, d = f.places(exact);
      // Compact notation names thousands: the word is chosen by the rounded number, so 999,999 is 1M.
      while (f.short && k < 4 && d.digits !== '0' && d.point > 3) {
        k++;
        d = f.places({ digits: exact.digits, point: exact.point - 3 * k });
      }
      const text = write(d, d.digits === '0' ? f.least({ point: 1 }) : f.least(d));
      const dot = text.indexOf('.');
      const whole = dot < 0 ? text : text.slice(0, dot);
      const grouped = whole.length >= f.from ? group(whole) : whole;
      return sign + grouped + (dot < 0 ? '' : text.slice(dot)) + WORDS[k];
    }
    resolvedOptions() {
      return { locale: 'en-US', numberingSystem: 'latn', style: 'decimal' };
    }
  }
  Object.defineProperty(globalThis, 'Intl', {
    value: Object.freeze({ NumberFormat }),
    writable: true,
    configurable: true,
    enumerable: false,
  });
}
"#;

/// The kit, as one function of the host function that runs the call's script. It returns the names a script
/// has in scope and the dry run, which draws at the chat's two widths in Parchment light, as the page does.
static KIT: LazyLock<String> = LazyLock::new(|| {
    format!(
        "(function (run) {{\n{core}\n{plot}\n\
         const S = {style}, LW = {words}, FW = {widths};\n\
         const measure = (t, s) => {{ let w = 0; for (const c of String(t)) w += FW.widths[c] ?? FW.missing; \
         return (w * s) / FW.unitsPerEm; }};\n\
         const C = figureCore(S, measure), kit = plotKit(C, S, LW), L = C.look('parchment', 'light');\n\
         return {{\n\
           names: [...Object.keys(kit.read([]).api), 'TABLE', 'INPUT', 'VALUE', 'V'],\n\
           dry: (text) => {{\n\
             const d = kit.dry(JSON.parse(text), run, {{ L }});\n\
             return {{ drawn: !!d.drawn, receipt: String(d.receipt), problems: d.problems ?? [], \
         main: d.main ?? null, marks: d.marks ?? null, counts: d.counts ?? null }};\n\
           }},\n\
         }};\n}})",
        core = figures::plain_script(figures::FIGURE_CORE, "figureCore"),
        plot = figures::plain_script(figures::PLOT_KIT, "plotKit"),
        style = figures::FIGURE_STYLE.trim(),
        words = figures::LOOK_WORDS.trim(),
        widths = figures::FONT_WIDTHS.trim(),
    )
});

/// The names the page leaves undefined around a script (`plot-page.js`). Undefined here too, so a script that
/// reaches for one fails the same way in both.
const SHADOW: &str =
    "fetch,XMLHttpRequest,WebSocket,EventSource,importScripts,open,navigator,location,parent,top";

/// The call's own script, compiled once as its own top-level strict script (a parse of a second script, not a
/// dynamic compile, so `SandboxHooks` refusing `eval` stays as it is), or the syntax error the page would throw.
struct Compiled {
    text: String,
    function: Result<JsFunction, JsError>,
}

thread_local! {
    static SCRIPT: RefCell<Option<Compiled>> = const { RefCell::new(None) };
}

/// Answer the worker role and exit, or return when this process is not the worker. Call it first in `main`,
/// before the runtime, logging and configuration, so a worker reads and writes nothing of the person's.
pub fn run_if_invoked() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(WORKER_MARKER)) {
        return;
    }
    let named = args.next();
    let role = Role::ALL
        .into_iter()
        .find(|role| named.as_deref() == Some(OsStr::new(role.arg())));
    let code = match role {
        Some(role) if args.next().is_none() => serve(role),
        _ => EXIT_ROLE,
    };
    std::process::exit(code);
}

/// Install the runners that start this binary as the worker, once per process. With no executable to start, no
/// runner is installed, and a figure is drawn with no dry run.
pub fn install_runner() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let vega = exe.clone();
    plot_runner::install(Arc::new(move |data: &str| spawn_worker(&exe, data)));
    plot_runner::install_vega(Arc::new(move |spec: &str| spawn_vega_worker(&vega, spec)));
}

/// The worker's whole life: limit its memory, read the call's data, dry-run it, answer.
fn serve(role: Role) -> i32 {
    limit_memory();
    let mut input = Vec::new();
    let read = std::io::stdin()
        .lock()
        .take(MAX_INPUT as u64 + 1)
        .read_to_end(&mut input);
    if read.is_err() || input.len() > MAX_INPUT {
        return EXIT_INPUT;
    }
    let Ok(text) = String::from_utf8(input) else {
        return EXIT_INPUT;
    };
    let answer = match role {
        Role::Plot => dry(&text),
        Role::Vega => dry_vega(&text),
    };
    if over_memory() {
        return EXIT_MEMORY;
    }
    match answer {
        Ok(answer) => {
            let mut out = std::io::stdout().lock();
            if out
                .write_all(answer.as_bytes())
                .and_then(|()| out.flush())
                .is_err()
            {
                return EXIT_STOPPED;
            }
            0
        }
        Err(sentence) if sentence == LOOP => EXIT_LOOP,
        Err(sentence) if sentence == DEPTH => EXIT_DEPTH,
        Err(_) => EXIT_STOPPED,
    }
}

/// Start `exe` as the worker on `data` and read its answer, or the sentence a stopped run is told. `None` when
/// the worker could not start, so the plot is drawn with no dry run rather than refused.
pub fn spawn_worker(exe: &Path, data: &str) -> Option<Result<String, String>> {
    spawn_worker_within(exe, data, TIME_LIMIT)
}

/// A place among the [`WORKERS_AT_ONCE`] workers that may run, held while one runs.
struct Place;

static PLACES: (std::sync::Mutex<usize>, std::sync::Condvar) =
    (std::sync::Mutex::new(0), std::sync::Condvar::new());

impl Place {
    fn take() -> Self {
        let (taken, freed) = &PLACES;
        let mut taken = taken
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while *taken >= WORKERS_AT_ONCE {
            taken = freed
                .wait(taken)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        *taken += 1;
        Place
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let (taken, freed) = &PLACES;
        let mut taken = taken
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *taken = taken.saturating_sub(1);
        freed.notify_one();
    }
}

/// [`spawn_worker`] with its own time limit, for tests that time a run.
#[doc(hidden)]
pub fn spawn_worker_within(
    exe: &Path,
    data: &str,
    limit: Duration,
) -> Option<Result<String, String>> {
    spawn_role_within(exe, Role::Plot, data, limit)
}

/// Start `exe` as the worker's `vega` role on a spec's JSON text and read its answer, as [`spawn_worker`] does.
pub fn spawn_vega_worker(exe: &Path, spec: &str) -> Option<Result<String, String>> {
    spawn_role_within(exe, Role::Vega, spec, TIME_LIMIT)
}

/// Start `exe` as the worker in `role` on `data`, waiting at most `limit`; the one place a worker is started.
#[doc(hidden)]
pub fn spawn_role_within(
    exe: &Path,
    role: Role,
    data: &str,
    limit: Duration,
) -> Option<Result<String, String>> {
    let _place = Place::take();
    let mut command = Command::new(exe);
    command
        .arg(WORKER_MARKER)
        .arg(role.arg())
        .env_clear()
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    biorouter_mcp::developer::shell::no_console_window_std(&mut command);
    let mut child = command.spawn().ok()?;
    let started = Instant::now();
    let input = child.stdin.take().map(|mut stdin| {
        let data = data.to_owned();
        std::thread::spawn(move || {
            let _ = stdin.write_all(data.as_bytes());
        })
    });
    let read = |pipe: Option<Box<dyn Read + Send>>, most: usize| {
        pipe.map(|pipe| {
            std::thread::spawn(move || {
                let mut out = Vec::new();
                let _ = pipe.take(most as u64 + 1).read_to_end(&mut out);
                out
            })
        })
    };
    let stdout = read(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        MAX_ANSWER,
    );
    let stderr = read(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        16 * 1024,
    );
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < limit => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let joined = |reader: Option<std::thread::JoinHandle<Vec<u8>>>| {
        reader
            .and_then(|reader| reader.join().ok())
            .unwrap_or_default()
    };
    if let Some(input) = input {
        let _ = input.join();
    }
    let (stdout, stderr) = (joined(stdout), joined(stderr));
    let Some(status) = status else {
        return Some(Err(timed_out(limit)));
    };
    // A failed allocation aborts with this line on every platform: Linux's address space limit and Windows' job
    // limit end the script that way.
    let out_of_memory = String::from_utf8_lossy(&stderr).contains("memory allocation of");
    Some(match status.code() {
        Some(0) if stdout.len() <= MAX_ANSWER => {
            String::from_utf8(stdout).map_err(|_| plot_runner::STOPPED.to_owned())
        }
        Some(EXIT_MEMORY) => Err(MEMORY.to_owned()),
        _ if out_of_memory => Err(MEMORY.to_owned()),
        Some(EXIT_LOOP) => Err(LOOP.to_owned()),
        Some(EXIT_DEPTH) => Err(DEPTH.to_owned()),
        _ => Err(plot_runner::STOPPED.to_owned()),
    })
}

/// The dry run in this process, on a thread of its own: the worker's body, and what tests call. `Ok` is the
/// answer's JSON text; `Err` is one of [`LOOP`], [`DEPTH`] or `plot_runner::STOPPED`.
pub fn dry(data: &str) -> Result<String, String> {
    let data = data.to_owned();
    on_worker_stack(move || dry_here(&data))
}

/// Any failure of the kit itself, which the model cannot fix by changing its script.
fn stopped<E>(_: E) -> String {
    plot_runner::STOPPED.to_owned()
}

fn dry_here(data_text: &str) -> Result<String, String> {
    let data: Value = serde_json::from_str(data_text).map_err(stopped)?;
    let mut ctx = Context::builder()
        .host_hooks(Rc::new(SandboxHooks))
        .build()
        .map_err(stopped)?;
    let limits = ctx.runtime_limits_mut();
    limits.set_loop_iteration_limit(MAX_LOOP_ITERATIONS);
    limits.set_recursion_limit(MAX_JS_RECURSION);
    limits.set_stack_size_limit(MAX_JS_STACK);

    ctx.eval(Source::from_bytes(INTL).with_path(Path::new("intl.js")))
        .map_err(stopped)?;
    ctx.eval(Source::from_bytes(TO_FIXED).with_path(Path::new("to-fixed.js")))
        .map_err(stopped)?;
    let make = ctx
        .eval(Source::from_bytes(KIT.as_bytes()).with_path(Path::new("plot-kit.js")))
        .map_err(stopped)?;
    let make = make
        .as_object()
        .and_then(|make| JsFunction::from_object(make.clone()))
        .ok_or_else(|| plot_runner::STOPPED.to_owned())?;
    let run = NativeFunction::from_fn_ptr(run_script).to_js_function(ctx.realm());
    let kit = make
        .call(&JsValue::undefined(), &[run.into()], &mut ctx)
        .map_err(stopped)?;
    let kit = kit
        .as_object()
        .ok_or_else(|| plot_runner::STOPPED.to_owned())?
        .clone();
    let names = kit
        .get(js_string!("names"), &mut ctx)
        .ok()
        .and_then(|names| names.to_json(&mut ctx).ok().flatten())
        .and_then(|names| serde_json::from_value::<Vec<String>>(names).ok())
        .ok_or_else(|| plot_runner::STOPPED.to_owned())?;
    let dry = kit
        .get(js_string!("dry"), &mut ctx)
        .ok()
        .and_then(|dry| {
            dry.as_object()
                .and_then(|dry| JsFunction::from_object(dry.clone()))
        })
        .ok_or_else(|| plot_runner::STOPPED.to_owned())?;

    // The page's wrapper: the script starts on the second line of figure-script.js, as the kit's `where` expects.
    let text = data
        .get("script")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let wrapped = format!(
        "(function({SHADOW}){{return function({}){{\"use strict\";\n{text}\n}}}})()",
        names.join(",")
    );
    let function =
        ctx.eval(Source::from_bytes(wrapped.as_bytes()).with_path(Path::new("figure-script.js")));
    // A script that closes the wrapper runs as it is read. A limit it reaches there ends the run, as one reached
    // later does; Boa cannot turn such an error into a value, so it is never placed as a syntax error.
    if let Some(sentence) = function.as_ref().err().and_then(limit_sentence) {
        return Err(sentence.to_owned());
    }
    let function = function
        .and_then(|value| {
            value
                .as_object()
                .and_then(|f| JsFunction::from_object(f.clone()))
                .ok_or_else(|| {
                    JsNativeError::typ()
                        .with_message("the script is not a function")
                        .into()
                })
        })
        .map_err(|error| syntax_error(error, &text, &mut ctx));
    SCRIPT.with(|script| *script.borrow_mut() = Some(Compiled { text, function }));

    // The page reads the data with JSON.parse, which reads every number exactly; so does this.
    let arg = JsValue::from(JsString::from(data_text));
    let out = dry.call(&JsValue::undefined(), &[arg], &mut ctx);
    let out = match out {
        Ok(out) => out.to_json(&mut ctx).ok().flatten(),
        Err(error) => {
            SCRIPT.with(|script| script.borrow_mut().take());
            return Err(limit_sentence(&error)
                .unwrap_or(plot_runner::STOPPED)
                .to_owned());
        }
    };
    SCRIPT.with(|script| script.borrow_mut().take());
    answer(out.ok_or_else(|| plot_runner::STOPPED.to_owned())?)
}

/// The most timers one spec's run may start; past it the answer is taken as it stands. Node's reference
/// (`scripts/figure-vega-reference.mjs`) stops at the same count.
pub const TIMERS_UP_TO: usize = 10_000;

/// The vega role's dry run of a spec's JSON text in this process, on a thread of its own: the worker's body, and
/// what tests call. `Ok` is the answer's JSON text; `Err` is one of [`LOOP`], [`DEPTH`] or `plot_runner::STOPPED`.
pub fn dry_vega(spec: &str) -> Result<String, String> {
    let spec = spec.to_owned();
    on_worker_stack(move || dry_vega_here(&spec))
}

fn on_worker_stack(
    run: impl FnOnce() -> Result<String, String> + Send + 'static,
) -> Result<String, String> {
    std::thread::Builder::new()
        .name("figure-dry-run".into())
        .stack_size(WORKER_STACK)
        .spawn(run)
        .map_err(|_| plot_runner::STOPPED.to_owned())?
        .join()
        .unwrap_or_else(|_| Err(plot_runner::STOPPED.to_owned()))
}

fn dry_vega_here(input: &str) -> Result<String, String> {
    let preview_spec = serde_json::from_str::<Value>(input)
        .ok()
        .filter(|request| request["biorouter_preview_v1"] == true)
        .and_then(|mut request| request.as_object_mut()?.remove("spec"))
        .map(|spec| spec.to_string());
    let spec = preview_spec.as_deref().unwrap_or(input);
    let preview = preview_spec.is_some();
    let ended = |error: JsError| {
        limit_sentence(&error)
            .unwrap_or(plot_runner::STOPPED)
            .to_owned()
    };
    let (mut ctx, figure) = vega_context(None).map_err(ended)?;
    let method = |name: &str, ctx: &mut Context| {
        figure
            .get(JsString::from(name), ctx)
            .ok()
            .and_then(|f| {
                f.as_object()
                    .and_then(|f| JsFunction::from_object(f.clone()))
            })
            .ok_or_else(|| plot_runner::STOPPED.to_owned())
    };
    let start = method("start", &mut ctx)?;
    let take = method("take", &mut ctx)?;
    // The figure's first pass runs inside `start`, the rest in the drain; a limit reached in either ends the run.
    start
        .call(
            &JsValue::undefined(),
            &[JsString::from(spec).into(), JsValue::from(preview)],
            &mut ctx,
        )
        .and_then(|_| drain(&mut ctx))
        .map_err(ended)?;
    let text = take
        .call(&JsValue::undefined(), &[], &mut ctx)
        .and_then(|text| text.to_string(&mut ctx))
        .map_err(ended)?
        .to_std_string_escaped();
    let mut out: Value = serde_json::from_str(&text).map_err(stopped)?;
    if let Some(Value::String(svg)) = out
        .as_object_mut()
        .and_then(|out| out.remove("preview_svg"))
    {
        if preview && svg.len() <= MAX_PREVIEW_SVG {
            if let Some(png) = figure_preview::rasterize(&svg) {
                out["preview_png"] = Value::String(png);
            }
        }
    }
    answer(out)
}

/// A context for the vega role: the plot role's sandbox and limits, then, in order, the number formats, what Boa
/// lacks, the small canvas, Vega, Vega-Lite, vega-interpreter and the dry run, which it returns. `vega_lite` stands
/// in for the embedded Vega-Lite, for the test that the published build still fails here.
fn vega_context(vega_lite: Option<&str>) -> Result<(Context, JsObject), JsError> {
    let mut ctx = Context::builder()
        .host_hooks(Rc::new(SandboxHooks))
        .build()?;
    let limits = ctx.runtime_limits_mut();
    limits.set_loop_iteration_limit(MAX_LOOP_ITERATIONS);
    limits.set_recursion_limit(MAX_JS_RECURSION);
    limits.set_stack_size_limit(MAX_JS_STACK);
    let mut load =
        |text: &str, path: &str| ctx.eval(Source::from_bytes(text).with_path(Path::new(path)));
    load(INTL, "intl.js")?;
    load(TO_FIXED, "to-fixed.js")?;
    load(plot_runner::VEGA_SHIMS, "shims.js")?;
    load(plot_runner::VEGA_CANVAS_SHIM, "canvas-shim.js")?;
    for name in figure_libraries::names() {
        let text = match vega_lite {
            Some(text) if name == figure_libraries::VEGA_LITE => text.into(),
            _ => figure_libraries::text(name),
        };
        load(&text, &format!("{name}.js"))?;
    }
    let figure = load(
        &format!(
            "({})({})",
            plot_runner::VEGA_DRY,
            figures::FONT_WIDTHS.trim()
        ),
        "dry.js",
    )?;
    let figure = figure
        .as_object()
        .ok_or_else(|| JsError::from(JsNativeError::typ().with_message("dry.js made no figure")))?;
    Ok((ctx, figure))
}

/// Run promise jobs and the shims' timers until none is left, at most [`TIMERS_UP_TO`] timers.
fn drain(ctx: &mut Context) -> JsResult<()> {
    let run_timer = ctx
        .global_object()
        .get(js_string!("__br_run_timer"), ctx)?
        .as_object()
        .and_then(|f| JsFunction::from_object(f.clone()))
        .ok_or_else(|| JsNativeError::typ().with_message("no timers"))?;
    for _ in 0..TIMERS_UP_TO {
        ctx.run_jobs()?;
        if !run_timer
            .call(&JsValue::undefined(), &[], ctx)?
            .to_boolean()
        {
            break;
        }
    }
    ctx.run_jobs()
}

/// Build the vega role's context, with `vega_lite` in place of the embedded Vega-Lite when given, and evaluate
/// `code` in it: its value as text, or the error that loading or `code` threw. For `tests/vega_dry_run.rs`.
#[doc(hidden)]
pub fn in_vega_context(vega_lite: Option<&str>, code: &str) -> Result<String, String> {
    let vega_lite = vega_lite.map(str::to_owned);
    let code = code.to_owned();
    on_worker_stack(move || {
        let (mut ctx, _) = match vega_context(vega_lite.as_deref()) {
            Ok(loaded) => loaded,
            Err(error) => return Err(format!("loading: {}", error_text(error))),
        };
        ctx.eval(Source::from_bytes(code.as_bytes()))
            .and_then(|value| value.to_string(&mut ctx))
            .map(|text| text.to_std_string_escaped())
            .map_err(error_text)
    })
}

/// An error as its kind and message: `ReferenceError: ...`.
fn error_text(error: JsError) -> String {
    match error.as_native() {
        Some(native) => native.to_string(),
        None => error.to_string(),
    }
}

/// What a run that reached one of the engine's limits is told: [`LOOP`] or [`DEPTH`]. `None` for any other error.
fn limit_sentence(error: &JsError) -> Option<&'static str> {
    match error
        .as_native()
        .map(|native| (&native.kind, native.message()))
    {
        Some((JsNativeErrorKind::RuntimeLimit, message)) if message.contains("loop") => Some(LOOP),
        Some((JsNativeErrorKind::RuntimeLimit, _)) => Some(DEPTH),
        _ => None,
    }
}

/// The answer as text the parent will read: at most [`MAX_ANSWER`] bytes. The mark list gives way first, then
/// the problems, which the receipt says again. The optional preview gives way before either.
fn answer(mut out: Value) -> Result<String, String> {
    let mut keep = MARKS_UP_TO;
    let mut text = out.to_string();
    if text.len() > MAX_ANSWER
        && out
            .as_object_mut()
            .is_some_and(|out| out.remove("preview_png").is_some())
    {
        text = out.to_string();
    }
    while text.len() > MAX_ANSWER && keep > 0 {
        keep /= 2;
        if let Some(Value::Object(marks)) = out.get_mut("marks") {
            for items in marks.values_mut() {
                if let Value::Array(items) = items {
                    items.truncate(keep);
                }
            }
        }
        text = out.to_string();
    }
    if text.len() > MAX_ANSWER {
        out["problems"] = json!([]);
        out["counts"] = Value::Null;
        if let Some(receipt) = out["receipt"].as_str() {
            out["receipt"] = Value::String(receipt.chars().take(4_000).collect());
        }
        text = out.to_string();
    }
    if text.len() > MAX_ANSWER {
        return Err(plot_runner::STOPPED.to_owned());
    }
    Ok(text)
}

/// The kit's `run`: the call's own script, compiled before the kit ran, called with the names the kit gives.
/// It runs no other text, so a script cannot reach the host through it.
fn run_script(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let asked = args.first().cloned().unwrap_or_default().to_string(ctx)?;
    let asked = asked.to_std_string_escaped();
    let function = SCRIPT.with(|script| {
        script
            .borrow()
            .as_ref()
            .filter(|compiled| compiled.text == asked)
            .map(|compiled| compiled.function.clone())
    });
    let Some(function) = function else {
        return Err(JsNativeError::typ()
            .with_message("only the call's own script runs")
            .into());
    };
    let function = function?;
    let values = args
        .get(2)
        .and_then(JsValue::as_object)
        .ok_or_else(|| JsNativeError::typ().with_message("run takes a list of values"))?
        .clone();
    let count = values.get(js_string!("length"), ctx)?.to_u32(ctx)?.min(64);
    let mut list = Vec::with_capacity(count as usize);
    for i in 0..count {
        list.push(values.get(i, ctx)?);
    }
    match function.call(&JsValue::undefined(), &list, ctx) {
        Ok(value) => Ok(value),
        // A limit is not the script's mistake to report: it ends the run.
        Err(error)
            if error
                .as_native()
                .is_some_and(JsNativeError::is_runtime_limit) =>
        {
            Err(error)
        }
        Err(error) => Err(located(error, &asked, ctx)),
    }
}

/// The error as the page's engine gives it: `stack` names the script's line, which Boa leaves out, and a call of
/// something that is not a function names what was called, as V8 does.
fn located(error: JsError, script: &str, ctx: &mut Context) -> JsError {
    let text = error.to_string();
    let frames: Vec<&str> = text.split("\n    at ").skip(1).collect();
    let Some((line, column)) = frames.iter().find_map(|frame| position(frame)) else {
        return error;
    };
    // Line 1 is the wrapper, which holds no script: a mistake the kit throws from a trap is placed there. A
    // one-line script can only mean its one line.
    let line = if line <= 1 && script.lines().count() == 1 {
        2
    } else {
        line
    };
    let in_script = frames
        .first()
        .is_some_and(|frame| frame.contains("figure-script.js:"));
    let renamed = match error.as_native() {
        Some(native)
            if in_script
                && matches!(native.kind, JsNativeErrorKind::Type)
                && native.message() == "not a callable function" =>
        {
            callee(script, line, column).map(|callee| {
                JsError::from(
                    JsNativeError::typ().with_message(format!("{callee} is not a function")),
                )
            })
        }
        _ => None,
    };
    let error = renamed.unwrap_or(error);
    let value = error.to_opaque(ctx);
    if let Some(object) = value.as_object() {
        let _ = object.define_property_or_throw(
            js_string!("stack"),
            PropertyDescriptor::builder()
                .value(JsString::from(
                    format!("figure-script.js:{line}:{column}").as_str(),
                ))
                .writable(true)
                .configurable(true)
                .enumerable(false),
            ctx,
        );
    }
    JsError::from_opaque(value)
}

/// A syntax error in the script, placed at its line as the page places it.
fn syntax_error(error: JsError, script: &str, ctx: &mut Context) -> JsError {
    let message = error.to_string();
    let line = regex::Regex::new(r"line (\d+)").ok().and_then(|at| {
        at.captures(&message)?
            .get(1)?
            .as_str()
            .parse::<usize>()
            .ok()
    });
    let value = error.to_opaque(ctx);
    if let (Some(object), Some(line)) = (value.as_object(), line) {
        let line = if line <= 1 && script.lines().count() == 1 {
            2
        } else {
            line
        };
        let _ = object.define_property_or_throw(
            js_string!("stack"),
            PropertyDescriptor::builder()
                .value(JsString::from(format!("figure-script.js:{line}").as_str()))
                .writable(true)
                .configurable(true)
                .enumerable(false),
            ctx,
        );
    }
    JsError::from_opaque(value)
}

/// `figure-script.js:LINE:COLUMN` in one frame of a backtrace.
fn position(frame: &str) -> Option<(usize, usize)> {
    let (_, after) = frame.split_once("figure-script.js:")?;
    let mut parts = after.split(|c: char| !c.is_ascii_digit());
    let line = parts.next()?.parse().ok()?;
    let column = parts.next().and_then(|c| c.parse().ok()).unwrap_or(0);
    Some((line, column))
}

/// What a call at `line:column` of the wrapper calls, when the column is the call's `(` and a plain name or
/// member chain stands before it: `r.weight.toFixed` in `r.weight.toFixed(1)`.
fn callee(script: &str, line: usize, column: usize) -> Option<String> {
    static CHAIN: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"[A-Za-z_$][\w$]*(?:\s*\??\.\s*#?[A-Za-z_$][\w$]*)*$")
            .expect("callee pattern")
    });
    let text: Vec<char> = script.lines().nth(line.checked_sub(2)?)?.chars().collect();
    let at = column.checked_sub(1)?;
    if text.get(at) != Some(&'(') {
        return None;
    }
    let before: String = text[..at].iter().collect();
    let chain = CHAIN.find(before.trim_end())?.as_str();
    Some(chain.split_whitespace().collect())
}

/// Hold the worker to [`MEMORY_LIMIT`]. If the limit cannot be set the worker still runs: it is another process,
/// which is the daemon's guarantee, and the parent's kill still bounds its time.
#[cfg(all(unix, not(target_os = "macos")))]
fn limit_memory() {
    let limit = libc::rlimit {
        rlim_cur: MEMORY_LIMIT as libc::rlim_t,
        rlim_max: MEMORY_LIMIT as libc::rlim_t,
    };
    // SAFETY: a plain system call on a value that lives through it.
    unsafe { libc::setrlimit(libc::RLIMIT_AS, &limit) };
}

/// macOS refuses `RLIMIT_AS` and `RLIMIT_DATA` below unlimited (measured: `EINVAL` for both), so a thread reads
/// the resident size every 50 ms and ends the process above the limit.
#[cfg(target_os = "macos")]
fn limit_memory() {
    let _ = std::thread::Builder::new()
        .name("figure-memory".into())
        .stack_size(256 * 1024)
        .spawn(|| loop {
            if resident() > MEMORY_LIMIT {
                // SAFETY: ends the process at once, running nothing of the script's thread.
                unsafe { libc::_exit(EXIT_MEMORY) };
            }
            std::thread::sleep(Duration::from_millis(50));
        });
}

#[cfg(target_os = "macos")]
fn resident() -> u64 {
    // SAFETY: `proc_taskinfo` is plain data, written by the kernel up to the size given.
    let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    let read = unsafe {
        libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTASKINFO,
            0,
            (&mut info as *mut libc::proc_taskinfo).cast(),
            size,
        )
    };
    if read == size {
        info.pti_resident_size
    } else {
        0
    }
}

/// Windows: a job object holding this one process to the limit.
#[cfg(windows)]
fn limit_memory() {
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: plain system calls on values that live through them. The job's handle stays open for the life of
    // the process, which is what keeps the limit.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return;
        }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.ProcessMemoryLimit = MEMORY_LIMIT as usize;
        let set = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        );
        if set != 0 {
            AssignProcessToJobObject(job, GetCurrentProcess());
        }
    }
}

#[cfg(not(any(unix, windows)))]
fn limit_memory() {}

/// Whether the run held more than the limit at any moment: the watchdog samples every 50 ms, and a script can
/// double a string past the limit and drop it in less.
#[cfg(target_os = "macos")]
fn over_memory() -> bool {
    // SAFETY: `rusage` is plain data the call fills.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    let read = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
    // macOS gives the peak in bytes.
    read == 0 && usage.ru_maxrss as u64 > MEMORY_LIMIT
}

#[cfg(not(target_os = "macos"))]
fn over_memory() -> bool {
    false
}

/// The worker's text for each `[options, value]`: `Intl.NumberFormat` with those options, or `toFixed` when the
/// options are a number of digits. Values are given as text ("0.1", "NaN", "-0"), which `Number` reads exactly.
/// For `tests/plot_cases.rs`, which holds both equal to Node's.
#[doc(hidden)]
pub fn shim_formats(pairs: &Value) -> Result<Vec<String>, String> {
    let mut ctx = Context::builder()
        .host_hooks(Rc::new(SandboxHooks))
        .build()
        .map_err(stopped)?;
    for (shim, path) in [(INTL, "intl.js"), (TO_FIXED, "to-fixed.js")] {
        ctx.eval(Source::from_bytes(shim).with_path(Path::new(path)))
            .map_err(|e| e.to_string())?;
    }
    let format = ctx
        .eval(Source::from_bytes(
            "(pairs) => pairs.map(([o, v]) => typeof o === 'number' ? Number(v).toFixed(o) \
             : new Intl.NumberFormat('en-US', o).format(Number(v)))",
        ))
        .map_err(|e| e.to_string())?;
    let format = format
        .as_object()
        .and_then(|f| JsFunction::from_object(f.clone()))
        .ok_or("no function")?;
    let pairs = JsValue::from_json(pairs, &mut ctx).map_err(|e| e.to_string())?;
    let texts = format
        .call(&JsValue::undefined(), &[pairs], &mut ctx)
        .and_then(|texts| texts.to_json(&mut ctx))
        .map_err(|e| e.to_string())?;
    serde_json::from_value(texts.unwrap_or_default()).map_err(|e| e.to_string())
}

/// The worker started from `exe`, for tests: `biorouterd` and `biorouter` beside a test binary.
pub fn worker_beside(test_exe: &Path) -> Option<PathBuf> {
    let dir = test_exe.parent()?.parent()?;
    ["biorouterd", "biorouter"].into_iter().find_map(|name| {
        let exe = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        exe.is_file().then_some(exe)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn main_of(file: &str) -> Vec<String> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(file);
        let source = std::fs::read_to_string(&path).unwrap();
        let (_, body) = source.split_once("\nfn main()").expect("fn main()");
        body.lines()
            .skip(1)
            .map(|line| {
                line.split("//")
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_owned()
            })
            .filter(|line| !line.is_empty())
            .collect()
    }

    /// Both binaries answer the worker before the runtime starts, on the line after the dictation worker (which
    /// `worker_entry_runs_first` keeps right after libnotify), with no feature gate, and install the runner.
    #[test]
    fn both_mains_answer_the_figure_worker_before_the_runtime() {
        for file in ["biorouter-server/src/main.rs", "biorouter-cli/src/main.rs"] {
            let statements = main_of(file);
            let at = |needle: &str| {
                statements
                    .iter()
                    .position(|s| s == needle)
                    .unwrap_or_else(|| panic!("{file}: main() has no {needle}"))
            };
            let dictation = at("biorouter_dictation::worker::run_if_invoked();");
            let worker = at("biorouter::figure_worker::run_if_invoked();");
            let install = at("biorouter::figure_worker::install_runner();");
            let runtime = statements
                .iter()
                .position(|s| s.contains("run_on_agent_stack"))
                .unwrap();
            assert_eq!(
                worker,
                dictation + 1,
                "{file}: the figure worker follows the dictation worker"
            );
            assert!(
                !statements[worker - 1].starts_with("#[cfg"),
                "{file}: no feature gate"
            );
            assert!(
                worker < install && install < runtime,
                "{file}: before the runtime"
            );
        }
    }

    #[test]
    fn a_call_names_what_it_called_as_v8_does() {
        let script = "const m = TABLE.map((r) => r.weight.toFixed(1))";
        assert_eq!(callee(script, 2, 44).as_deref(), Some("r.weight.toFixed"));
        assert_eq!(callee("foo (1)", 2, 5).as_deref(), Some("foo"));
        // Not at a call: no guess.
        assert_eq!(callee(script, 2, 43), None);
        assert_eq!(callee("x[0](1)", 2, 5), None);
        assert_eq!(
            position("<anonymous> (figure-script.js:2:44)"),
            Some((2, 44))
        );
        assert_eq!(position("dry (plot-kit.js:4:1)"), None);
    }

    /// One formatter used again and again writes what Node's does each time: what it keeps is never another
    /// number's text, and 0 and -0, which a `Map` holds as one key, still print apart.
    #[test]
    fn a_formatter_used_again_writes_as_node_does() {
        let mut ctx = Context::builder()
            .host_hooks(Rc::new(SandboxHooks))
            .build()
            .unwrap();
        ctx.eval(Source::from_bytes(INTL)).unwrap();
        let written = ctx
            .eval(Source::from_bytes(
                "const values = [0, -0, 0, 1.5, -0, 1.5, 1234, NaN, NaN, -0, 1234, Infinity, -Infinity];\n\
                 JSON.stringify([{maximumSignificantDigits: 3}, {minimumFractionDigits: 1, maximumFractionDigits: 1}, \
                 {notation: 'compact'}].map((o) => { const f = new Intl.NumberFormat('en-US', o); \
                 return values.map((v) => f.format(v)); }))",
            ))
            .unwrap()
            .to_string(&mut ctx)
            .unwrap()
            .to_std_string_escaped();
        // As Node 24 prints them.
        let node = json!([
            [
                "0", "-0", "0", "1.5", "-0", "1.5", "1,230", "NaN", "NaN", "-0", "1,230", "∞", "-∞"
            ],
            [
                "0.0", "-0.0", "0.0", "1.5", "-0.0", "1.5", "1,234.0", "NaN", "NaN", "-0.0",
                "1,234.0", "∞", "-∞"
            ],
            ["0", "-0", "0", "1.5", "-0", "1.5", "1.2K", "NaN", "NaN", "-0", "1.2K", "∞", "-∞"],
        ]);
        assert_eq!(serde_json::from_str::<Value>(&written).unwrap(), node);
    }

    /// The vega role's drain runs promise jobs and the shims' timers, earliest first, until none is left; a loop
    /// the limit ends inside a timer is that limit's error; and a timer that sets another for ever stops at
    /// [`TIMERS_UP_TO`] rather than holding the worker until its time is up.
    #[test]
    fn the_drain_runs_jobs_and_timers_and_ends_at_a_limit_or_the_cap() {
        let mut ctx = shims_only();
        ctx.eval(Source::from_bytes(
            "globalThis.seen = [];\n\
             setTimeout(() => seen.push('b'), 20);\n\
             setTimeout(() => { seen.push('a'); setTimeout(() => seen.push('c'), 15); }, 10);\n\
             Promise.resolve().then(() => seen.push('job'));",
        ))
        .unwrap();
        drain(&mut ctx).unwrap();
        let seen = ctx.eval(Source::from_bytes("seen.join()")).unwrap();
        assert_eq!(
            seen.to_string(&mut ctx).unwrap().to_std_string_escaped(),
            "job,a,b,c"
        );

        let mut ctx = shims_only();
        ctx.eval(Source::from_bytes(
            "setTimeout(() => { while (true) {} }, 5)",
        ))
        .unwrap();
        let error = drain(&mut ctx).expect_err("a timer that never ends");
        assert_eq!(limit_sentence(&error), Some(LOOP));

        let mut ctx = shims_only();
        ctx.eval(Source::from_bytes(
            "globalThis.ticks = 0; const tick = () => { ticks++; setTimeout(tick, 1); }; tick();",
        ))
        .unwrap();
        drain(&mut ctx).unwrap();
        let ticks = ctx.eval(Source::from_bytes("ticks")).unwrap();
        assert_eq!(
            ticks.to_number(&mut ctx).unwrap(),
            (TIMERS_UP_TO + 1) as f64
        );
    }

    /// Boa 0.21 panics when a loop limit ends a promise job (`error.rs`: the limit "cannot be converted to an
    /// opaque type"). The run still ends with a sentence, on its own thread: the limit's, or `STOPPED` while Boa
    /// panics. Never a hang, never the caller's thread.
    #[test]
    fn a_limit_inside_a_promise_job_ends_the_run_with_a_sentence() {
        let ended = on_worker_stack(|| {
            let mut ctx = shims_only();
            ctx.eval(Source::from_bytes(
                "Promise.resolve().then(() => { while (true) {} })",
            ))
            .map_err(stopped)?;
            drain(&mut ctx).map(|()| String::new()).map_err(|error| {
                limit_sentence(&error)
                    .unwrap_or(plot_runner::STOPPED)
                    .to_owned()
            })
        });
        assert!(
            ended == Err(LOOP.to_owned()) || ended == Err(plot_runner::STOPPED.to_owned()),
            "{ended:?}"
        );
    }

    /// A sandboxed context with the loop limit and the vega role's shims, and nothing else.
    fn shims_only() -> Context {
        let mut ctx = Context::builder()
            .host_hooks(Rc::new(SandboxHooks))
            .build()
            .unwrap();
        ctx.runtime_limits_mut()
            .set_loop_iteration_limit(MAX_LOOP_ITERATIONS);
        ctx.eval(Source::from_bytes(plot_runner::VEGA_SHIMS))
            .unwrap();
        ctx
    }

    #[test]
    fn vega_preview_adds_a_png_to_the_existing_drawing_answer() {
        use base64::{engine::general_purpose::STANDARD, Engine as _};

        let spec = json!({
            "width": 120,
            "height": 80,
            "data": {"values": [{"x": "A", "y": 2}, {"x": "B", "y": 3}]},
            "mark": "bar",
            "encoding": {
                "x": {"field": "x", "type": "nominal"},
                "y": {"field": "y", "type": "quantitative"}
            }
        });
        let legacy: Value = serde_json::from_str(&dry_vega(&spec.to_string()).unwrap()).unwrap();
        let request = json!({"biorouter_preview_v1": true, "spec": spec});
        let mut with_preview: Value =
            serde_json::from_str(&dry_vega(&request.to_string()).unwrap()).unwrap();
        assert_eq!(legacy["drawn"], true);
        let png = with_preview
            .as_object_mut()
            .unwrap()
            .remove("preview_png")
            .unwrap();
        let png = STANDARD.decode(png.as_str().unwrap()).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(png.windows(4).any(|chunk| chunk == b"IDAT"));
        assert_eq!(with_preview, legacy);
    }

    #[test]
    fn a_preview_does_not_reduce_the_existing_receipt() {
        let mut out = json!({"drawn": true, "receipt": "Drawn: one point.", "problems": []});
        let legacy = answer(out.clone()).unwrap();
        out["preview_png"] = Value::String("x".repeat(MAX_ANSWER));
        assert_eq!(answer(out).unwrap(), legacy);
    }

    #[test]
    fn an_answer_gives_up_its_marks_before_it_passes_a_mebibyte() {
        let item = json!({"name": "x".repeat(200), "group": null, "rank": 1, "v": {}});
        let out = json!({"drawn": true, "receipt": "Drawn: many points.", "problems": [],
            "marks": {"point": vec![item; 5_000]}});
        let text = answer(out).unwrap();
        assert!(text.len() <= MAX_ANSWER);
        let read: Value = serde_json::from_str(&text).unwrap();
        let kept = read["marks"]["point"].as_array().unwrap().len();
        assert!(kept > 0 && kept < 5_000, "{kept}");
    }
}
