//! The plot dry run (generic-plot.md 9.3) against the page: every case of `plot-cases.json` drawn by the worker
//! gives the receipt the page gives, the `Intl` shim formats as Node's `Intl` does, a script reaches nothing of the
//! host, and the worker process is stopped by time and memory.
//!
//! This binary is its own worker: the constructor below answers `__br-figure-worker plot` before the harness
//! starts, as `biorouterd`'s `main` does, so the spawned worker is the real code path with no binary to build.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use biorouter::figure_worker::{self, MEMORY, TIME_LIMIT};
use biorouter_mcp::autovisualiser::plot_runner::{self, Runner};
use biorouter_mcp::A2uiRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, RawContent, ResourceContents};
use serde_json::{json, Value};

biorouter::keep_this_test_binary_off_the_os_credential_store!();

#[ctor::ctor]
fn answer_the_worker_role() {
    figure_worker::run_if_invoked();
}

/// Held by a test that times the worker, and by one that keeps a worker busy for many seconds, so the second does
/// not slow the first past its bound.
fn timed() -> MutexGuard<'static, ()> {
    static TIMED: Mutex<()> = Mutex::new(());
    TIMED.lock().unwrap_or_else(|held| held.into_inner())
}

fn figure_folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../biorouter-mcp/src/autovisualiser/figure")
}

fn cases() -> Vec<Value> {
    let text = std::fs::read_to_string(figure_folder().join("plot-cases.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn case(name: &str) -> Value {
    cases()
        .into_iter()
        .find(|case| case["name"] == name)
        .unwrap_or_else(|| panic!("no case {name}"))
}

fn dry(data: &Value) -> Result<Value, String> {
    figure_worker::dry(&data.to_string()).map(|text| serde_json::from_str(&text).unwrap())
}

/// The receipt of a script, which the tests make throw what they saw.
fn receipt_of(script: &str) -> String {
    let data = json!({"title": "probe", "table": "a,b\n1,2", "script": script});
    dry(&data).unwrap()["receipt"].as_str().unwrap().to_owned()
}

fn this_binary_as_worker(data: &Value) -> Option<Result<String, String>> {
    figure_worker::spawn_worker(&std::env::current_exe().unwrap(), &data.to_string())
}

#[test]
fn every_case_draws_as_the_page_does() {
    let cases = cases();
    assert!(cases.len() >= 80, "{} cases", cases.len());
    let lanes = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 8));
    let mut found: Vec<(String, String, String, u128)> = std::thread::scope(|scope| {
        let lanes: Vec<_> = (0..lanes)
            .map(|lane| {
                let cases = &cases;
                scope.spawn(move || {
                    cases
                        .iter()
                        .skip(lane)
                        .step_by(lanes)
                        .map(|case| {
                            let started = Instant::now();
                            let got = match dry(&case["data"]) {
                                Ok(out) => out["receipt"].as_str().unwrap_or_default().to_owned(),
                                Err(sentence) => format!("refused: {sentence}"),
                            };
                            (
                                case["name"].as_str().unwrap().to_owned(),
                                case["receipt"].as_str().unwrap().to_owned(),
                                got,
                                started.elapsed().as_millis(),
                            )
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        lanes
            .into_iter()
            .flat_map(|lane| lane.join().unwrap())
            .collect()
    });
    found.sort_by_key(|(_, _, _, ms)| std::cmp::Reverse(*ms));
    let slowest: Vec<String> = found
        .iter()
        .take(3)
        .map(|(name, _, _, ms)| format!("{name} {ms} ms"))
        .collect();
    eprintln!("slowest: {}", slowest.join(", "));
    let differ: Vec<String> = found
        .iter()
        .filter(|(_, want, got, _)| want != got)
        .map(|(name, want, got, _)| format!("{name}\n  page:   {want}\n  worker: {got}"))
        .collect();
    assert!(
        differ.is_empty(),
        "{} of {} differ:\n{}",
        differ.len(),
        found.len(),
        differ.join("\n")
    );
}

#[test]
fn the_intl_shim_formats_as_node_does() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/plot-intl.json");
    let groups: serde_json::Map<String, Value> =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut total = 0;
    let mut differ = Vec::new();
    for (options, rows) in &groups {
        let options: Value = serde_json::from_str(options).unwrap();
        let rows = rows.as_array().unwrap();
        let pairs: Vec<Value> = rows.iter().map(|row| json!([options, row[0]])).collect();
        let texts = figure_worker::shim_formats(&Value::Array(pairs)).unwrap();
        for (row, text) in rows.iter().zip(texts) {
            total += 1;
            if row[1].as_str() != Some(text.as_str()) {
                differ.push(format!("{options} {}: node {} shim {text}", row[0], row[1]));
            }
        }
    }
    assert!(total > 13_000, "{total}");
    assert!(
        differ.is_empty(),
        "{} of {total} differ:\n{}",
        differ.len(),
        differ.join("\n")
    );
}

/// Boa's own `toFixed` reads past its buffer on a carry (99.96 to one place), so the worker brings its own.
#[test]
fn to_fixed_gives_what_v8_gives() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/plot-to-fixed.json");
    let rows: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let pairs: Vec<Value> = rows.iter().map(|row| json!([row[0], row[1]])).collect();
    let texts = figure_worker::shim_formats(&Value::Array(pairs)).unwrap();
    let differ: Vec<String> = rows
        .iter()
        .zip(texts)
        .filter(|(row, text)| row[2].as_str() != Some(text.as_str()))
        .map(|(row, text)| {
            format!(
                "({}).toFixed({}): node {} worker {text}",
                row[1], row[0], row[2]
            )
        })
        .collect();
    assert!(rows.len() > 5_000, "{}", rows.len());
    assert!(
        differ.is_empty(),
        "{} differ:\n{}",
        differ.len(),
        differ.join("\n")
    );
}

/// The worker gives a script nothing of the host: no file, network, process or environment reader, and no
/// compiler of strings. Each name is undefined, or refused.
#[test]
fn a_script_reaches_no_host() {
    let receipt = receipt_of(
        "const seen = {};\n\
         for (const name of ['fs', 'require', 'print', 'console', 'fetch', 'Deno', 'process', 'std', 'os', \
         'module', 'exports', 'location', 'navigator', 'XMLHttpRequest', 'WebSocket', 'importScripts', \
         'Bun', 'global', 'window', 'document', 'run', 'kit', 'plotKit', 'figureCore', '__figureRun']) \
         seen[name] = typeof globalThis[name];\n\
         let compiled; try { compiled = typeof Function('return 1'); } catch (e) { compiled = 'refused ' + e.name; }\n\
         let evaluated; try { evaluated = (0, eval)('1'); } catch (e) { evaluated = 'refused ' + e.name; }\n\
         const loaded = import('fs');\n\
         throw new Error(JSON.stringify({ seen, compiled, evaluated, loaded: loaded instanceof Promise, \
         fetch: typeof fetch, location: typeof location, std: typeof std }));",
    );
    let said = receipt
        .split_once("Error: ")
        .and_then(|(_, rest)| rest.rsplit_once(". Line").map(|(json, _)| json))
        .unwrap_or_else(|| panic!("{receipt}"));
    let seen: Value = serde_json::from_str(said).unwrap_or_else(|_| panic!("{receipt}"));
    for (name, what) in seen["seen"].as_object().unwrap() {
        assert_eq!(what, "undefined", "{name}");
    }
    assert!(
        seen["compiled"].as_str().unwrap().starts_with("refused"),
        "{seen}"
    );
    assert!(
        seen["evaluated"].as_str().unwrap().starts_with("refused"),
        "{seen}"
    );
    // A dynamic import is a promise no loader answers: nothing is read.
    assert_eq!(seen["loaded"], true);
    for name in ["fetch", "location", "std"] {
        assert_eq!(seen[name], "undefined", "{name}");
    }
}

/// Each plot fixture of `tests/fixtures/figures`, with the receipt of the case it was made from (a fixture is its
/// case's data with `look` and `_moves` left out).
fn plot_fixtures() -> Vec<(String, Value, String)> {
    let cases = cases();
    let folder =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../biorouter-mcp/tests/fixtures/figures");
    let mut found: Vec<(String, Value, String)> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter_map(|path| {
            let name = path.file_name()?.to_string_lossy().into_owned();
            (name == "plot.json" || name.starts_with("plot-")).then_some((name, path))
        })
        .map(|(name, path)| {
            let fixture: Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            let case = cases
                .iter()
                .find(|case| {
                    ["title", "script", "layers", "table"]
                        .iter()
                        .all(|key| case["data"][key] == fixture["data"][key])
                })
                .unwrap_or_else(|| panic!("{name} is no case of plot-cases.json"));
            let receipt = case["receipt"].as_str().unwrap().to_owned();
            (name, fixture["data"].clone(), receipt)
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(found.len() >= 5, "{} plot fixtures", found.len());
    found
}

/// The receipt the spawned worker gives, or the sentence it was stopped with, and how long it took.
fn through_the_worker(data: &Value) -> (String, u128) {
    let started = Instant::now();
    let got = match this_binary_as_worker(data).expect("the worker starts") {
        Ok(text) => serde_json::from_str::<Value>(&text).unwrap()["receipt"]
            .as_str()
            .unwrap()
            .to_owned(),
        Err(sentence) => format!("refused: {sentence}"),
    };
    (got, started.elapsed().as_millis())
}

/// Every plot fixture draws through the spawned worker, under the worker's own time limit, in whatever build this
/// is. A debug build runs Boa unoptimised, and `plot-controls.json` took 2.7 s there: with the release limit the
/// owner's dev app refused it.
#[test]
fn every_plot_fixture_draws_through_the_spawned_worker() {
    let differ: Vec<String> = plot_fixtures()
        .into_iter()
        .filter_map(|(name, data, want)| {
            let (got, ms) = through_the_worker(&data);
            eprintln!("{ms:>6} ms  {name}");
            (got != want).then(|| format!("{name} {ms} ms\n  page:   {want}\n  worker: {got}"))
        })
        .collect();
    assert!(differ.is_empty(), "{}", differ.join("\n"));
}

/// Large plots the tool accepts, as the model sends them: a 10,000 point scatter, a table at the 256 KiB limit
/// (28,000 rows of two short numbers) as points and as one line, and 50,000 points the script makes from one row,
/// the kit's mark limit. Each with the receipt it must give.
fn large_plots() -> Vec<(String, Value, String)> {
    let scatter: String = (0..10_000)
        .map(|i| {
            let y = (i * 7_919) % 10_007;
            format!("\n{i},{}.{:02}", y / 100, y % 100)
        })
        .collect();
    let largest: String = (0..28_000)
        .map(|i| {
            let y = (i * 7_919) % 100;
            format!("\n{},{}.{}", i % 1_000, y / 10, y % 10)
        })
        .collect();
    let largest = format!("x,y{largest}");
    assert!(
        Value::String(largest.clone()).to_string().len() <= 256 * 1024,
        "the largest table is one the tool accepts"
    );
    let table =
        |rows: &str, script: &str| json!({"title": "Many points", "table": rows, "script": script});
    vec![
        (
            "10,000 points".to_owned(),
            table(
                &format!("x,y{scatter}"),
                "plot(TABLE, {x: 'x', y: 'y'}).points()",
            ),
            "Drawn: 10000 points.".to_owned(),
        ),
        (
            "28,000 rows as points".to_owned(),
            table(&largest, "plot(TABLE, {x: 'x', y: 'y'}).points()"),
            "Drawn: 28000 points.".to_owned(),
        ),
        (
            "28,000 rows as a line".to_owned(),
            table(&largest, "plot(TABLE, {x: 'x', y: 'y'}).line()"),
            "Drawn: 1 line.".to_owned(),
        ),
        (
            "50,000 points made by the script".to_owned(),
            json!({"title": "Every read", "table": [{"n": 50_000}],
                "script": "const reads = Array.from({length: TABLE[0].n}, (_, i) => ({position: i, depth: (i * 7919) % 100}));\n\
                           plot(reads, {x: 'position', y: 'depth'}).points()"}),
            "Drawn: 50000 points.".to_owned(),
        ),
    ]
}

/// The gate of 9.3, for a release build: every plot fixture through the spawned worker within 1.5 s, and every
/// case of `plot-cases.json` with the page's receipt, so no case is stopped by the clock in place of its own
/// sentence (`too-many-marks` took 2.0 s and was told "ran for 2 s" under the first limit). The large plots draw
/// within half the time limit, which leaves the other half for a slower or busier machine.
/// `cargo test --release -p biorouter --test plot_cases -- --ignored --nocapture the_gate`
#[test]
#[ignore = "times the worker; run in a release build"]
fn the_gate() {
    let mut failed = Vec::new();
    for (name, data, want) in plot_fixtures() {
        let (got, ms) = through_the_worker(&data);
        println!("{ms:>6} ms  {name}");
        if ms > 1_500 || got != want {
            failed.push(format!("{name} {ms} ms\n  page:   {want}\n  worker: {got}"));
        }
    }
    let half = TIME_LIMIT.as_millis() / 2;
    for (name, data, want) in large_plots() {
        let (got, ms) = through_the_worker(&data);
        println!("{ms:>6} ms  large: {name}");
        if ms > half || got != want {
            failed.push(format!(
                "{name} {ms} ms (at most {half} ms)\n  want:   {want}\n  worker: {got}"
            ));
        }
    }
    for case in &cases() {
        let (got, ms) = through_the_worker(&case["data"]);
        println!("{ms:>6} ms  case {}", case["name"].as_str().unwrap());
        if got != case["receipt"].as_str().unwrap() {
            failed.push(format!(
                "{} {ms} ms\n  page:   {}\n  worker: {got}",
                case["name"], case["receipt"]
            ));
        }
    }
    assert!(failed.is_empty(), "the gate fails:\n{}", failed.join("\n"));
}

/// A plot past the kit's 50,000 marks gets the kit's own sentence, however far past: the marks are counted before
/// they are made. They were counted after, and past about 315,000 points the clock or the memory limit stopped the
/// worker first and said that instead.
///
/// Nothing here is timed, since the time is the script's own. In a debug build on an M4 Max, building 2,000,000 rows
/// took 19.8 s and the plot call after it 0.6 s, as after 400,000 rows. On a CI runner the whole run took 72 s, and
/// the test that timed it failed there.
#[test]
fn far_too_many_marks_are_said_before_they_are_made() {
    let _timed = timed();
    let refused = |written: &str| {
        format!(
            "The plot would draw {written} marks; it draws 50,000 at most. Join rows with of, or bin them with .hist()."
        )
    };
    // 1,000,000 rows, as a model makes them. A kit that made their marks first was still making them when the
    // worker's time ran out, 150 s in a debug build, and the clock's sentence came back instead.
    let data = json!({"title": "Every read", "table": [{"n": 1_000_000}],
        "script": "const reads = Array.from({length: TABLE[0].n}, (_, i) => ({position: i, depth: (i * 7919) % 100}));\n\
                   plot(reads, {x: 'position', y: 'depth'}).points()"});
    let (got, ms) = through_the_worker(&data);
    eprintln!("{ms:>6} ms  1,000,000 points");
    assert_eq!(
        got,
        format!("This figure could not be drawn. {}", refused("1,000,000")),
        "{ms} ms"
    );
    // 100,000 rows behind a proxy that notes each row the kit reads. The plot call refuses them once the count passes
    // 50,000, so it reads 50,001. A kit that made the marks first gave the same sentence after 102 s, once the script
    // had ended, so only the count tells the two apart.
    let data = json!({"title": "Every read", "table": [{"n": 100_000}],
        "script": "const read = new Set();\n\
                   const reads = new Proxy(Array.from({length: TABLE[0].n}, (_, i) => ({position: i, depth: (i * 7919) % 100})), \
                   {get: (rows, key, proxy) => { if (typeof key === 'string' && /^\\d+$/.test(key)) read.add(key); return Reflect.get(rows, key, proxy); }});\n\
                   try { plot(reads, {x: 'position', y: 'depth'}).points(); } \
                   catch (e) { throw new Error(`The kit read ${read.size} rows. ${e.message}`); }"});
    let (got, ms) = through_the_worker(&data);
    eprintln!("{ms:>6} ms  100,000 points, each read noted");
    assert!(got.contains(&refused("100,000")), "{ms} ms: {got}");
    let read: usize = got
        .split("The kit read ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .and_then(|count| count.parse().ok())
        .unwrap_or_else(|| {
            panic!("the plot call did not refuse the rows, so their marks were made first: {got}")
        });
    assert!(
        read <= 50_001,
        "the kit read {read} of 100,000 rows before it refused them"
    );
}

/// The page reads the data with `JSON.parse`, which reads every number exactly. The worker does too, so a value
/// serde_json would read one step off (126.44999999999999 as 126.45) prints as it does on the page.
#[test]
fn the_worker_reads_numbers_as_the_page_does() {
    let text = r#"{"title": "probe", "table": [{"a": 126.44999999999999, "b": 0.30000000000000004}], "script": "throw new Error(TABLE[0].a + ' ' + TABLE[0].b.toFixed(17) + ' ' + TABLE[0].a.toFixed(1))"}"#;
    let answer: Value = serde_json::from_str(&figure_worker::dry(text).unwrap()).unwrap();
    let receipt = answer["receipt"].as_str().unwrap();
    // As Node prints them: `126.44999999999999 0.30000000000000004 126.4`.
    assert!(
        receipt.contains("Error: 126.44999999999999 0.30000000000000004 126.4."),
        "{receipt}"
    );
}

/// Why the built daemon could not be checked. On a developer's machine that is said and the test passes, since
/// `cargo test -p biorouter` builds no daemon; under CI (`CI` set), where the workspace's integration binaries
/// build `biorouterd` beside this one, it fails, so the check cannot pass by being skipped.
fn not_checked(why: String) {
    if std::env::var_os("CI").is_some_and(|ci| !ci.is_empty() && ci != "false") {
        panic!("{why}; CI builds biorouterd with the workspace's integration binaries");
    }
    eprintln!("{why}; not checked");
}

/// The newest change to what the worker is built from: its source and the figure files it compiles in.
fn worker_source_changed() -> Option<std::time::SystemTime> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/figure_worker.rs");
    std::fs::read_dir(figure_folder())
        .ok()?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .chain([source])
        .filter_map(|path| {
            std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .ok()
        })
        .max()
}

/// The built daemon answers as this process does, when one built from this tree is there (`cargo build -p
/// biorouter-server`). One built before the worker's source last changed is not this tree's, so it is left out,
/// except under CI (`not_checked`).
#[test]
fn the_built_daemon_is_a_worker_too() {
    let Some(daemon) = figure_worker::worker_beside(&std::env::current_exe().unwrap()) else {
        return not_checked("no biorouterd beside this test binary".to_owned());
    };
    let built = std::fs::metadata(&daemon)
        .and_then(|meta| meta.modified())
        .ok();
    if built < worker_source_changed() {
        return not_checked(format!(
            "{} is older than the worker's source",
            daemon.display()
        ));
    }
    let data = case("01-bars-sem")["data"].clone();
    let spawned = figure_worker::spawn_worker(&daemon, &data.to_string())
        .expect("it starts")
        .unwrap_or_else(|said| panic!("{} was stopped: {said}", daemon.display()));
    assert_eq!(
        serde_json::from_str::<Value>(&spawned).unwrap(),
        dry(&data).unwrap()
    );
}

#[test]
fn the_worker_answers_as_this_process_does() {
    let data = case("01-bars-sem")["data"].clone();
    let started = Instant::now();
    let spawned = this_binary_as_worker(&data)
        .expect("the worker starts")
        .unwrap();
    eprintln!("worker: {} ms", started.elapsed().as_millis());
    let spawned: Value = serde_json::from_str(&spawned).unwrap();
    assert_eq!(spawned, dry(&data).unwrap());
    assert_eq!(spawned["main"], "bar");
}

/// The worker's environment holds no variable of the parent's. A stand-in for the worker prints what it got.
#[cfg(unix)]
#[test]
fn the_worker_gets_an_empty_environment() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let stand_in = dir.path().join("worker");
    std::fs::write(&stand_in, "#!/bin/sh\nexec /usr/bin/env\n").unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let printed = figure_worker::spawn_worker(&stand_in, "{}")
        .expect("the stand-in starts")
        .unwrap_or_else(|said| panic!("the stand-in was stopped: {said}"));
    for line in printed.lines() {
        let name = line.split('=').next().unwrap();
        // What the shell sets for itself is not the parent's.
        assert!(
            ["PWD", "SHLVL", "_", "OLDPWD"].contains(&name),
            "the worker was given {name}"
        );
    }
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    assert!(!printed.contains("CARGO_MANIFEST_DIR") && !printed.contains("HOME="));
}

#[test]
fn a_thirty_fold_string_is_refused() {
    let data = json!({"title": "big", "table": "a,b\n1,2",
        "script": "let s = 'x';\nfor (let i = 0; i < 30; i++) s += s;\nplot({x: 'a', y: 'b'}).points()"});
    let started = Instant::now();
    let refused = this_binary_as_worker(&data).expect("the worker starts");
    eprintln!("refused in {} ms", started.elapsed().as_millis());
    assert_eq!(refused, Err(MEMORY.to_owned()));
}

#[test]
fn a_busy_loop_is_stopped() {
    let _timed = timed();
    // One loop that never ends is ended by the loop limit, long before the clock: its own sentence, within a
    // tenth of the time limit (the shipped app: about 0.1 s, at most 1.5 s; a debug build: about 1.5 s, at most
    // 15 s).
    let data =
        json!({"title": "busy", "table": "a,b\n1,2", "script": "while (true) {}\nplot().points()"});
    let started = Instant::now();
    let refused = this_binary_as_worker(&data).expect("the worker starts");
    let ms = started.elapsed().as_millis();
    assert_eq!(refused, Err(figure_worker::LOOP.to_owned()), "{ms} ms");
    assert!(ms < TIME_LIMIT.as_millis() / 10, "{ms} ms");
    // Loops each under the limit, called from one that never ends, are ended by the clock, which the sentence
    // names. Timed with a 2 s clock, whatever this build's own limit is.
    let data = json!({"title": "busy", "table": "a,b\n1,2",
        "script": "const f = () => { for (let j = 0; j < 100000; j++); };\nfor (;;) f();"});
    let limit = std::time::Duration::from_secs(2);
    let started = Instant::now();
    let exe = std::env::current_exe().unwrap();
    let refused = figure_worker::spawn_worker_within(&exe, &data.to_string(), limit)
        .expect("the worker starts");
    let ms = started.elapsed().as_millis();
    assert_eq!(
        refused,
        Err("The script ran for 2 s and did not finish; nothing was drawn.".to_owned()),
        "{ms} ms"
    );
    assert!((1_900..4_000).contains(&ms), "{ms} ms");
    assert_eq!(
        figure_worker::timed_out(TIME_LIMIT),
        format!(
            "The script ran for {} s and did not finish; nothing was drawn.",
            TIME_LIMIT.as_secs()
        )
    );
}

/// A script can close the page's wrapper and run as it is read, before the kit calls it. A limit it reaches there
/// is said as any other, and the worker does not fail: Boa cannot turn a limit's error into a value, so placing it
/// as a syntax error used to stop the worker with "The figure check stopped before it finished".
#[test]
fn a_script_that_closes_the_wrapper_is_ended_as_any_other() {
    let outside = |body: &str| {
        json!({"title": "outside", "table": "a,b\n1,2",
               "script": format!("}}}})();\n{body}\n;(function(){{return function(){{")})
    };
    for (body, said) in [
        ("while (true) {}", figure_worker::LOOP),
        ("const f = () => f(); f();", figure_worker::DEPTH),
    ] {
        let data = outside(body);
        assert_eq!(
            this_binary_as_worker(&data).expect("the worker starts"),
            Err(said.to_owned()),
            "{body}"
        );
        assert_eq!(
            figure_worker::dry(&data.to_string()),
            Err(said.to_owned()),
            "{body}"
        );
    }
    // Loops each under the limit, from one that never ends: the clock ends it, and says so.
    let data = outside("const f = () => { for (let j = 0; j < 100000; j++); };\nfor (;;) f();");
    let exe = std::env::current_exe().unwrap();
    let refused = figure_worker::spawn_worker_within(
        &exe,
        &data.to_string(),
        std::time::Duration::from_secs(2),
    )
    .expect("the worker starts");
    assert_eq!(
        refused,
        Err("The script ran for 2 s and did not finish; nothing was drawn.".to_owned())
    );
}

/// No more than `WORKERS_AT_ONCE` workers run at once, however many plots are drawn together: each may hold
/// 768 MiB. A stand-in for the worker counts the others running beside it.
#[cfg(unix)]
#[test]
fn only_a_few_workers_run_at_once() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let running = dir.path().join("running");
    std::fs::create_dir(&running).unwrap();
    let stand_in = dir.path().join("worker");
    // The environment is cleared, so every program is named by its path.
    std::fs::write(
        &stand_in,
        "#!/bin/sh\nread dir\n: > \"$dir/$$\"\n/bin/sleep 0.4\nset -- \"$dir\"/*\nn=$#\n/bin/rm \"$dir/$$\"\necho $n\n",
    )
    .unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let data = format!("{}\n", running.display());
    let seen: Vec<usize> = std::thread::scope(|scope| {
        let runs: Vec<_> = (0..3 * figure_worker::WORKERS_AT_ONCE)
            .map(|_| {
                scope.spawn(|| {
                    figure_worker::spawn_worker(&stand_in, &data)
                        .expect("the stand-in starts")
                        .unwrap_or_else(|said| panic!("the stand-in was stopped: {said}"))
                        .trim()
                        .parse::<usize>()
                        .unwrap()
                })
            })
            .collect();
        runs.into_iter().map(|run| run.join().unwrap()).collect()
    });
    let most = seen.iter().copied().max().unwrap();
    assert!(
        (1..=figure_worker::WORKERS_AT_ONCE).contains(&most),
        "{most} ran at once: {seen:?}"
    );
}

fn in_process() -> Arc<Runner> {
    Arc::new(|data: &str| Some(figure_worker::dry(data)))
}

fn text_of(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|content| match &content.raw {
            RawContent::Text(text) => Some(text.text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn html_of(result: &CallToolResult) -> String {
    use base64::Engine as _;
    result
        .content
        .iter()
        .find_map(|content| match &content.raw {
            RawContent::Resource(resource) => match &resource.resource {
                ResourceContents::BlobResourceContents { blob, .. } => Some(
                    String::from_utf8(
                        base64::engine::general_purpose::STANDARD
                            .decode(blob)
                            .unwrap(),
                    )
                    .unwrap(),
                ),
                ResourceContents::TextResourceContents { text, .. } => Some(text.clone()),
            },
            _ => None,
        })
        .expect("a page")
}

async fn render_figure_with(
    runner: Option<Arc<Runner>>,
    arguments: Value,
) -> Result<CallToolResult, String> {
    let params = serde_json::from_value(arguments).unwrap();
    plot_runner::scoped(runner, A2uiRouter::new().render_figure(Parameters(params)))
        .await
        .map_err(|error| error.message.to_string())
}

async fn render_figure(arguments: Value) -> Result<CallToolResult, String> {
    render_figure_with(Some(in_process()), arguments).await
}

/// The line a look is said in, after the receipt.
fn look_line(result: &CallToolResult) -> String {
    let text = text_of(result);
    text.lines()
        .find(|line| line.starts_with("Look"))
        .unwrap_or_else(|| panic!("no look line:\n{text}"))
        .to_owned()
}

/// 6.1: a look on a plot is judged against what its dry run drew. `only: {"top": 3}` on the bars of `01` says
/// nothing is wrong and names the three tallest bars it drew; with no dry run the look is left to the page.
#[tokio::test]
async fn a_look_on_a_plot_is_judged_against_what_it_drew() {
    let data = case("01-bars-sem")["data"].clone();
    let call = json!({"kind": "plot", "data": data, "look": {"only": {"top": 3}}});
    let drawn = render_figure(call.clone()).await.unwrap();
    let text = text_of(&drawn);
    assert!(
        text.contains("Drawn: 6 bars, 6 error bars, 36 points, 3 brackets."),
        "{text}"
    );
    assert_eq!(
        look_line(&drawn),
        "Look: now only top 3 (Het, KO, KO) in color, the rest gray."
    );
    let html = html_of(&drawn);
    assert!(html.contains("\"seen\":{\"main\":\"bar\"") && html.contains("plotPage("));

    // With no dry run there are no marks to name: the look is the page's to apply.
    let unchecked = render_figure_with(None, call).await.unwrap();
    assert!(text_of(&unchecked).contains("The page says what was drawn."));
    assert!(
        !look_line(&unchecked).contains("(Het, KO, KO)"),
        "{}",
        look_line(&unchecked)
    );
    assert!(!html_of(&unchecked).contains("\"seen\":"));
}

#[tokio::test]
async fn a_plot_draws_alone_and_as_a_report_panel() {
    let data = case("01-bars-sem")["data"].clone();
    let alone = render_figure(json!({"kind": "plot", "data": data}))
        .await
        .unwrap();
    assert!(html_of(&alone).contains("plotPage(document.getElementById('figure')"));

    let report = json!({"title": "Report", "panels": [
        {"title": "Weights", "figure": {"tool": "render_figure", "params": {"kind": "plot", "data": data}}},
        {"title": "Again", "figure": {"kind": "plot", "data": data}}
    ]});
    let params = serde_json::from_value(report).unwrap();
    let drawn = plot_runner::scoped(
        Some(in_process()),
        A2uiRouter::new().render_dashboard(Parameters(params)),
    )
    .await
    .unwrap();
    let text = text_of(&drawn);
    assert!(!text.contains("could not"), "{text}");
    let html = html_of(&drawn);
    // The kit is held once in the report, however many plots it has.
    assert_eq!(
        html.matches("data-autovis-asset=\"plot\"").count(),
        1,
        "{text}"
    );
}

#[tokio::test]
async fn a_script_that_fails_makes_no_page() {
    let data = case("mistake-script-error");
    let refused = render_figure(json!({"kind": "plot", "data": data["data"]}))
        .await
        .unwrap_err();
    // The kit's receipt, then where the plot's words are, once.
    assert_eq!(
        refused,
        format!(
            "{} `describe_figure` with kind `plot` gives its words.",
            data["receipt"].as_str().unwrap()
        )
    );
}
