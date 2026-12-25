//! The questions that ask before a tool runs and before a plan is carried out, answered at a
//! real pseudo terminal: the real `biorouter session` against a scripted model on loopback, in a
//! fresh root.
//!
//! Enter alone never approves. A question opens on Deny or No, its first answer, so the keys
//! that move up lead nowhere, and what was typed while the reply was still running (an Enter
//! held, or one that ends a sentence) neither answers it nor moves its choice. The full screen
//! chat's own loop is tested key by key beside it, in
//! `session::tui::tests`; here it answers one real card. The Biorouter Copilot question is
//! tested in `session::tests`, where nothing can start Copilot.
#![cfg(unix)]

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// How long a step may take on a loaded machine.
const PATIENCE: Duration = Duration::from_secs(90);
/// How long a question is watched to see that it still waits.
const STILL: Duration = Duration::from_millis(600);

const ENTER: &[u8] = b"\r";
const UP: &str = "\x1b[A";
const DOWN: &str = "\x1b[B";
/// The key that `refused_while_typing` types over and over. The terminal's echo of it, and the
/// bell it rings when its line is full, are left out of what a chat shows.
const FLOOD: u8 = b'~';
/// What the ordinary chat says of a question that it did not ask, after what it refused.
const NOT_ASKED: &str = "keys were still arriving when the question opened. If you pasted text, \
                         part of it was dropped and the rest goes to the chat as your next \
                         messages.";
/// What the ordinary chat writes when it reads the next message.
const PROMPT: &str = "\x1b[?2004h";

/// One request of the chat's turn, or of its planner, waiting for its reply.
struct ModelTurn {
    connection: TcpStream,
    request: String,
}

impl ModelTurn {
    fn send(mut self, kind: &str, body: &str) {
        // The chat may be gone by now (a cancelled turn); its own checks say so.
        let _ = write!(
            self.connection,
            "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        );
    }

    fn reply(self, block: Value, delta: Value, stop: &str) {
        let events = [
            json!({"type": "message_start", "message": {"id": "msg", "model": "claude-sonnet-4-5",
                "usage": {"input_tokens": 3, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": block}),
            json!({"type": "content_block_delta", "index": 0, "delta": delta}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "message_delta", "delta": {"stop_reason": stop},
                "usage": {"output_tokens": 1}}),
            json!({"type": "message_stop"}),
        ];
        let body: String = events
            .iter()
            .map(|event| format!("data: {event}\n\n"))
            .collect();
        self.send("text/event-stream", &body);
    }

    /// The answer to a request that does not stream, as the planner's does not.
    fn say_at_once(self, text: &str) {
        let message = json!({"id": "msg", "type": "message", "role": "assistant",
            "model": "claude-sonnet-4-5", "content": [{"type": "text", "text": text}],
            "stop_reason": "end_turn", "usage": {"input_tokens": 3, "output_tokens": 1}});
        self.send("application/json", &message.to_string());
    }

    fn say(self, text: &str) {
        self.reply(
            json!({"type": "text", "text": ""}),
            json!({"type": "text_delta", "text": text}),
            "end_turn",
        );
    }

    fn call(self, id: &str, tool: &str, input: &Value) {
        self.reply(
            json!({"type": "tool_use", "id": id, "name": tool, "input": {}}),
            json!({"type": "input_json_delta", "partial_json": input.to_string()}),
            "tool_use",
        );
    }
}

/// A model on loopback. A request that offers tools is a turn of the chat, handed to the test,
/// and so is one to the planner. Whether the planner's answer is a plan is always answered yes,
/// and any other request (a title) is answered at once.
fn scripted_model() -> (String, mpsc::Receiver<ModelTurn>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback model");
    let host = format!("http://{}", listener.local_addr().unwrap());
    let (turns, received) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let _ = stream.set_read_timeout(Some(PATIENCE));
            let mut request = Vec::new();
            let mut bytes = [0u8; 65536];
            let body = loop {
                match stream.read(&mut bytes) {
                    Ok(0) | Err(_) => break None,
                    Ok(count) => request.extend_from_slice(&bytes[..count]),
                }
                let text = String::from_utf8_lossy(&request);
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    continue;
                };
                let length: usize = head
                    .to_ascii_lowercase()
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:")?.trim().parse().ok())
                    .unwrap_or(0);
                if body.len() >= length {
                    break Some(body.to_string());
                }
            };
            let Some(request) = body else { continue };
            let is_a_turn =
                request.contains("\"tools\":[") || request.contains("You are a specialized");
            let is_it_a_plan = request.contains("Reply only with the classification label");
            let turn = ModelTurn {
                connection: stream,
                request,
            };
            if is_it_a_plan {
                turn.say_at_once("plan");
            } else if !is_a_turn {
                turn.say("ok");
            } else if turns.send(turn).is_err() {
                return;
            }
        }
    });
    (host, received)
}

/// What a card asks about: the call that raises it, and how to tell that it ran.
struct Ask {
    tool: &'static str,
    input: Value,
    ran: Box<dyn Fn() -> bool>,
}

struct Chat {
    child: Child,
    keyboard: std::fs::File,
    screen: Arc<Mutex<Vec<u8>>>,
    /// Reads the terminal into `screen` until `closing`, which it looks at after each read.
    reader: Option<JoinHandle<()>>,
    closing: Arc<AtomicBool>,
    seen: usize,
    turns: mpsc::Receiver<ModelTurn>,
    root: tempfile::TempDir,
    calls: usize,
}

impl Chat {
    /// `biorouter session` in `mode`, waiting for its first message.
    fn start(mode: &str, classic: bool) -> Self {
        let root = tempfile::tempdir().expect("sandbox");
        for folder in ["config", "home/.mozilla", "work"] {
            std::fs::create_dir_all(root.path().join(folder)).expect("folders");
        }
        std::fs::write(
            root.path().join("config/config.yaml"),
            format!(
                "BIOROUTER_MODE: {mode}\nBIOROUTER_MAX_TURNS: 100\nBIOROUTER_PLANNER_PROVIDER: \
                 anthropic\nBIOROUTER_PLANNER_MODEL: claude-sonnet-4-5\nextensions:\n  \
                 code_execution:\n    enabled: false\n    type: platform\n    name: \
                 code_execution\n    description: ''\n    bundled: true\n    available_tools: []\n"
            ),
        )
        .expect("config");
        let (host, turns) = scripted_model();

        // Terminals and chats are made one at a time, so that no chat inherits the keyboard end
        // of a terminal, its own or another test's: only then does closing it end the terminal.
        static STARTING: Mutex<()> = Mutex::new(());
        let starting = STARTING.lock().unwrap();
        let (mut master, mut slave) = (-1, -1);
        let size = libc::winsize {
            ws_row: 40,
            ws_col: 120,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: openpty writes two new descriptors into `master` and `slave`; the name and
        // the terminal settings are not asked for or given.
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, 0, "openpty: {}", std::io::Error::last_os_error());
        // SAFETY: both descriptors are new and owned by nothing else.
        let (master, slave) =
            unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        // SAFETY: `master` is open.
        let rc = unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
        assert_eq!(rc, 0, "close on exec: {}", std::io::Error::last_os_error());
        // SAFETY: `slave` is open and `size` outlives the call.
        let rc = unsafe { libc::ioctl(slave.as_raw_fd(), libc::TIOCSWINSZ, &size) };
        assert_eq!(rc, 0, "winsize: {}", std::io::Error::last_os_error());

        let mut command = Command::new(env!("CARGO_BIN_EXE_biorouter"));
        command
            .args(["session", "--local", "--with-builtin", "developer"])
            .args(["--provider", "anthropic", "--model", "claude-sonnet-4-5"])
            .current_dir(root.path().join("work"))
            .env("BIOROUTER_PATH_ROOT", root.path())
            .env("HOME", root.path().join("home"))
            .env("BIOROUTER_DISABLE_KEYRING", "true")
            .env("ANTHROPIC_API_KEY", "placeholder-never-sent")
            .env("ANTHROPIC_HOST", host)
            .env("TERM", "xterm")
            .env("NO_COLOR", "1")
            .stdin(Stdio::from(slave.try_clone().expect("stdin")))
            .stdout(Stdio::from(slave.try_clone().expect("stdout")))
            .stderr(Stdio::from(slave));
        if classic {
            command.env("BIOROUTER_CLI_CLASSIC", "1");
        }
        let child = command.spawn().expect("session process");
        drop(command);
        drop(starting);

        let keyboard = std::fs::File::from(master);
        let mut reader = keyboard.try_clone().expect("reader");
        let screen = Arc::new(Mutex::new(Vec::new()));
        let shown = Arc::clone(&screen);
        let closing = Arc::new(AtomicBool::new(false));
        let closed = Arc::clone(&closing);
        let reader = std::thread::spawn(move || {
            let mut bytes = [0u8; 4096];
            while let Ok(count @ 1..) = reader.read(&mut bytes) {
                let drawn = bytes[..count].iter().filter(|b| ![FLOOD, 7].contains(b));
                shown.lock().unwrap().extend(drawn);
                if closed.load(Ordering::SeqCst) {
                    break;
                }
            }
        });
        let mut chat = Self {
            child,
            keyboard,
            screen,
            reader: Some(reader),
            closing,
            seen: 0,
            turns,
            root,
            calls: 0,
        };
        chat.wait_for(if classic { PROMPT } else { "Send a message" });
        chat
    }

    fn press(&mut self, keys: &[u8]) {
        self.keyboard.write_all(keys).expect("press keys");
    }

    /// The keys in `moves` one by one, as a person presses them, then Enter.
    fn choose(&mut self, moves: &[&str]) {
        for key in moves {
            self.press(key.as_bytes());
            std::thread::sleep(Duration::from_millis(100));
        }
        self.press(ENTER);
    }

    fn shown(&self) -> String {
        String::from_utf8_lossy(&self.screen.lock().unwrap()).into_owned()
    }

    /// Wait until `text` is drawn after what was last waited for, then for the terminal to
    /// settle into reading keys.
    fn wait_for(&mut self, text: &str) {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let drawn = {
                let screen = self.screen.lock().unwrap();
                screen[self.seen..]
                    .windows(text.len())
                    .position(|window| window == text.as_bytes())
            };
            if let Some(at) = drawn {
                self.seen += at + text.len();
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {text:?}: {}",
                self.shown()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(300));
    }

    fn next_turn(&mut self) -> ModelTurn {
        self.turns
            .recv_timeout(PATIENCE)
            .unwrap_or_else(|_| panic!("the chat asked the model nothing: {}", self.shown()))
    }

    /// Has the model call `ask`'s tool in answer to `turn`, with `typed` typed while its reply
    /// ran, and waits for the question it raises. The question must then still be waiting.
    fn raise(&mut self, turn: ModelTurn, ask: &Ask, typed: &[u8], question: &str) {
        self.press(typed);
        std::thread::sleep(Duration::from_millis(200));
        self.calls += 1;
        turn.call(&format!("toolu_{}", self.calls), ask.tool, &ask.input);
        self.wait_for(question);
        assert!(
            matches!(
                self.turns.recv_timeout(STILL),
                Err(mpsc::RecvTimeoutError::Timeout)
            ),
            "{typed:?}, typed before the question, answered it (ran: {}): {}",
            (ask.ran)(),
            self.shown()
        );
        assert!(!(ask.ran)(), "it ran before it was answered");
    }

    /// Asks for a plan with `typed` typed while the planner works, and waits for the question
    /// whether to carry it out. The question must then still be waiting.
    fn plan(&mut self, typed: &[u8]) {
        self.press(b"/plan write the file\r");
        let planner = self.next_turn();
        self.press(typed);
        std::thread::sleep(Duration::from_millis(200));
        planner.say_at_once("1. Write the file.");
        self.wait_for("◆  Do you want to clear message history & act on this plan?");
        let started = self.turns.recv_timeout(STILL).is_ok();
        let answered =
            String::from_utf8_lossy(&self.screen.lock().unwrap()[self.seen..]).contains(PROMPT);
        assert!(
            !started && !answered,
            "{typed:?}, typed before the question, answered it (started: {started}, saved mode: \
             {}): {}",
            self.saved_mode(),
            self.shown()
        );
    }

    /// Waits for the plan's question to be answered with No: the chat asks for the next message.
    fn no_plan_started(&mut self) {
        let deadline = Instant::now() + PATIENCE;
        while !String::from_utf8_lossy(&self.screen.lock().unwrap()[self.seen..]).contains(PROMPT) {
            assert!(
                self.turns.try_recv().is_err() && Instant::now() < deadline,
                "the plan was started without a Yes: {}",
                self.shown()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        self.wait_for(PROMPT);
        assert!(self.turns.try_recv().is_err(), "started: {}", self.shown());
        assert_eq!(self.saved_mode(), "approve");
    }

    /// The permission mode that `config.yaml` holds.
    fn saved_mode(&self) -> String {
        let yaml = std::fs::read_to_string(self.root.path().join("config/config.yaml"))
            .expect("read the config");
        yaml.lines()
            .find_map(|line| line.strip_prefix("BIOROUTER_MODE: "))
            .unwrap_or_else(|| panic!("no saved mode: {yaml}"))
            .to_string()
    }

    /// Closes the terminal under a question that waits, so its answer cannot be read, and waits
    /// for the chat to end.
    fn close_terminal(&mut self) {
        self.closing.store(true, Ordering::SeqCst);
        // The choice moves, and drawing that ends the reader's last read.
        self.press(DOWN.as_bytes());
        self.reader.take().unwrap().join().expect("reader");
        self.keyboard = std::fs::File::open("/dev/null").expect("null");
        let deadline = Instant::now() + PATIENCE;
        while self.child.try_wait().expect("wait").is_none() {
            assert!(Instant::now() < deadline, "the chat outlived its terminal");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Raises `question` with keys that keep arriving, as a large paste does. True when it was
    /// not asked, which the line `why` says. The keys may pause just as it opens: it is then
    /// asked, and Enter says no to it.
    fn refused_while_typing(&mut self, raise: impl FnOnce(), question: &str, why: &str) -> bool {
        let mut keyboard = self.keyboard.try_clone().expect("keyboard");
        let typing = Arc::new(AtomicBool::new(true));
        let still = Arc::clone(&typing);
        std::thread::spawn(move || {
            while still.load(Ordering::SeqCst) && keyboard.write_all(&[FLOOD; 1024]).is_ok() {}
        });
        std::thread::sleep(Duration::from_millis(100));
        raise();
        let deadline = Instant::now() + PATIENCE;
        let refused = loop {
            let shown =
                String::from_utf8_lossy(&self.screen.lock().unwrap()[self.seen..]).into_owned();
            if shown.contains(why) || shown.contains(question) {
                break shown.contains(why);
            }
            assert!(
                Instant::now() < deadline,
                "neither asked nor refused: {}",
                self.shown()
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        typing.store(false, Ordering::SeqCst);
        self.wait_for(if refused { why } else { question });
        if !refused {
            self.press(ENTER);
        }
        refused
    }
}

impl Drop for Chat {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Every way to answer the question `ask` raises in the ordinary chat. It opens on Deny, and the
/// answer below that allows once. `ask` is given a number above the last one.
fn ordinary_chat(mode: &str, question: &str, ask: impl Fn(&Chat, usize) -> Ask) {
    // An answered question is drawn again with a hollow mark.
    let question = &format!("◆  {question}");
    let mut chat = Chat::start(mode, true);
    chat.press(b"go\r");
    let mut turn = chat.next_turn();
    let down_enter = format!("{DOWN}\r");
    // What was typed before the question opened, and what is pressed before Enter once it waits.
    // cliclack's list also moves up on h and k, and down on j and l.
    let denials: [(&[u8], &[&str]); 8] = [
        (b"", &[]),
        (b"", &["o", "k"]),
        (b"", &[UP]),
        (b"", &["h"]),
        (ENTER, &[]),
        (b"\r\r\r", &[]),
        (down_enter.as_bytes(), &[]),
        (b"later\r", &[]),
    ];
    for (n, (typed, pressed)) in denials.into_iter().enumerate() {
        let denied = ask(&chat, 10 * n);
        chat.raise(turn, &denied, typed, question);
        chat.choose(pressed);
        turn = chat.next_turn();
        assert!(
            !(denied.ran)(),
            "{pressed:?} and Enter approved a call, after {typed:?} was typed: {}",
            chat.shown()
        );
        // In between, because the sixth refusal in a row is the last call that asks at all.
        if n % 3 == 2 {
            let allowed = ask(&chat, 10 * n + 5);
            chat.raise(turn, &allowed, b"", question);
            chat.choose(&[DOWN]);
            turn = chat.next_turn();
            assert!((allowed.ran)(), "Allow did not run it: {}", chat.shown());
        }
    }

    // Ctrl+C, then Esc: each ends the turn and the chat asks for the next message.
    for (n, key) in [(100, b"\x03"), (101, b"\x1b")] {
        let left = ask(&chat, n);
        chat.raise(turn, &left, b"", question);
        chat.press(key);
        chat.wait_for(PROMPT);
        assert!(!(left.ran)(), "{key:?} ran it: {}", chat.shown());
        chat.press(b"go on\r");
        turn = chat.next_turn();
    }
}

fn touches(path: PathBuf) -> Box<dyn Fn() -> bool> {
    Box::new(move || path.exists())
}

#[test]
fn a_tool_call_in_the_ordinary_chat() {
    let question = "Biorouter would like to call the above tool, do you allow?";
    ordinary_chat("approve", question, |chat, n| Ask {
        tool: "developer__shell",
        input: json!({"command": format!("touch ran-{n}")}),
        ran: touches(chat.root.path().join(format!("work/ran-{n}"))),
    });
}

/// A card that says why it asks, so it offers no "Always allow".
#[test]
fn a_tool_call_with_a_warning_in_the_ordinary_chat() {
    ordinary_chat("auto", "Do you allow this tool call?", |chat, n| {
        let file = chat.root.path().join(format!("home/.mozilla/ran-{n}"));
        Ask {
            tool: "developer__shell",
            input: json!({"command": format!("touch '{}'", file.display())}),
            ran: touches(file),
        }
    });
}

#[test]
fn a_folder_outside_the_working_folder_in_the_ordinary_chat() {
    ordinary_chat("auto", "Do you allow this tool call?", |chat, n| {
        // A folder of its own: a refused one stays refused for the turn.
        let folder = chat.root.path().join(format!("outside-{n}"));
        std::fs::create_dir_all(&folder).expect("outside folder");
        let file = folder.join("ran.txt");
        Ask {
            tool: "developer__text_editor",
            input: json!({"command": "write", "path": file, "file_text": "ran"}),
            ran: touches(file),
        }
    });
}

/// Raising the turn limit asks; every raise here is above the last.
#[test]
fn a_settings_card_in_the_ordinary_chat() {
    ordinary_chat("auto", "Make this change?", |chat, n| {
        let config = chat.root.path().join("config/config.yaml");
        let turns = 2000 + n;
        Ask {
            tool: "settings__change",
            input: json!({"action": "set",
                "params": {"changes": [{"id": "approvals.max_turns", "value": turns}]}}),
            ran: Box::new(move || {
                std::fs::read_to_string(&config).is_ok_and(|yaml| yaml.contains(&turns.to_string()))
            }),
        }
    });
}

/// A question that opens while a large paste still arrives is not asked: the call is denied, one
/// line says why, and the chat goes on.
#[test]
fn a_tool_call_while_keys_keep_arriving_in_the_ordinary_chat() {
    let mut chat = Chat::start("approve", true);
    chat.press(b"go\r");
    let mut turn = chat.next_turn();
    let mut refused = false;
    for n in 1..=20 {
        let call = json!({"command": format!("touch ran{n}")});
        refused = chat.refused_while_typing(
            || turn.call(&format!("toolu_{n}"), "developer__shell", &call),
            "◆  Biorouter would like to call the above tool",
            &format!("Not allowed: {NOT_ASKED}"),
        );
        turn = chat.next_turn();
        assert!(
            !chat.root.path().join(format!("work/ran{n}")).exists(),
            "it ran: {}",
            chat.shown()
        );
        if refused {
            break;
        }
    }
    assert!(refused, "every question was asked: {}", chat.shown());
    assert!(
        turn.request.contains("Nobody allowed this tool call"),
        "the model was told something else: {}",
        turn.request
    );
    turn.say("Then not.");
    chat.wait_for(PROMPT);
    chat.press(b"go on\r");
    chat.next_turn();
}

/// The same for a plan: it is not started, and the saved mode stays as it was.
#[test]
fn a_plan_while_keys_keep_arriving_in_the_ordinary_chat() {
    let mut chat = Chat::start("approve", true);
    chat.press(b"/plan write the file\r");
    let refused = (1..=20).any(|_| {
        let planner = chat.next_turn();
        let refused = chat.refused_while_typing(
            || planner.say_at_once("1. Write the file."),
            "◆  Do you want to clear message history & act on this plan?",
            &format!("The plan was not started: {NOT_ASKED}"),
        );
        chat.wait_for(PROMPT);
        assert!(chat.turns.try_recv().is_err(), "started: {}", chat.shown());
        assert_eq!(chat.saved_mode(), "approve");
        // Plan mode holds, so the next message asks the planner again.
        chat.press(b"again\r");
        refused
    });
    assert!(refused, "every question was asked: {}", chat.shown());
    chat.next_turn();
}

#[test]
fn a_plan_in_the_ordinary_chat() {
    let mut chat = Chat::start("approve", true);
    let down_enter = format!("{DOWN}\r");
    // Typed before the question opened, and pressed before Enter once it waits.
    let refusals: [(&[u8], &[&str]); 9] = [
        (b"", &[]),
        (ENTER, &[]),
        (b"\r\r\r", &[]),
        (down_enter.as_bytes(), &[]),
        (b"later, yes\r", &[]),
        // A y that ends what the person was typing starts nothing.
        (b"", &["y"]),
        (b"", &[UP]),
        (b"", &["h"]),
        (b"", &["o", "k"]),
    ];
    for (typed, pressed) in refusals {
        chat.plan(typed);
        chat.choose(pressed);
        chat.no_plan_started();
    }
    chat.plan(b"");
    chat.press(b"\x1b");
    chat.no_plan_started();

    chat.plan(b"");
    chat.choose(&[DOWN]);
    let act = chat.next_turn();
    assert!(act.request.contains("1. Write the file."));
    assert_eq!(chat.saved_mode(), "auto", "while the plan is carried out");
    act.say("Done.");
    chat.wait_for(PROMPT);
    assert_eq!(chat.saved_mode(), "approve");
}

/// The saved mode is put back when the step that carries out the plan ends with an error too,
/// here because the terminal is gone while a call of that step asks.
#[test]
fn a_plan_that_fails_in_the_ordinary_chat() {
    let mut chat = Chat::start("approve", true);
    chat.plan(b"");
    chat.choose(&[DOWN]);
    let act = chat.next_turn();
    let ask = Ask {
        tool: "developer__shell",
        input: json!({"command": "touch ran"}),
        ran: touches(chat.root.path().join("work/ran")),
    };
    chat.raise(
        act,
        &ask,
        b"",
        "◆  Biorouter would like to call the above tool",
    );
    assert_eq!(chat.saved_mode(), "auto", "while the plan is carried out");
    chat.close_terminal();
    assert!(!(ask.ran)(), "it ran without an answer");
    assert_eq!(chat.saved_mode(), "approve");
}

/// The full screen chat at a real terminal: Enter alone denies, and so do two Ups and Enter, the
/// keys that bring back an earlier message. Neither saves a permission. Down still allows.
#[test]
fn a_tool_call_in_the_full_screen_chat() {
    let mut chat = Chat::start("approve", false);
    chat.press(b"go\r");
    let mut turn = chat.next_turn();
    let permissions = chat.root.path().join("config/permission.yaml");
    let answers: [(&[&str], bool); 3] = [(&[], false), (&[UP, UP], false), (&[DOWN], true)];
    for (n, (moves, runs)) in answers.into_iter().enumerate() {
        let file = chat.root.path().join(format!("work/ran-{n}"));
        let ask = Ask {
            tool: "developer__shell",
            input: json!({"command": format!("touch ran-{n}")}),
            ran: touches(file),
        };
        chat.raise(turn, &ask, b"", "Tool approval");
        chat.choose(moves);
        turn = chat.next_turn();
        assert_eq!((ask.ran)(), runs, "{moves:?} and Enter: {}", chat.shown());
        let saved = std::fs::read_to_string(&permissions).unwrap_or_default();
        assert!(!saved.contains(ask.tool), "{moves:?} and Enter: {saved}");
    }
}
