//! The question that asks before a tool runs, answered at a real pseudo terminal: the real
//! `biorouter session` against a scripted model on loopback, in a fresh root.
//!
//! Enter alone never approves. The question opens on Deny, and what was typed while the reply
//! was still running (an Enter held, or one that ends a sentence) neither answers it nor moves
//! its choice. The full screen chat's own loop is tested key by key beside it, in
//! `session::tui::tests`; here it answers one real card.
#![cfg(unix)]

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// How long a step may take on a loaded machine.
const PATIENCE: Duration = Duration::from_secs(90);
/// How long a question is watched to see that it still waits.
const STILL: Duration = Duration::from_millis(600);

const ENTER: &[u8] = b"\r";
const UP: &str = "\x1b[A";
const DOWN: &str = "\x1b[B";

/// One request of the chat's turn, waiting for its reply.
struct ModelTurn(TcpStream);

impl ModelTurn {
    fn reply(mut self, block: Value, delta: Value, stop: &str) {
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
        // The chat may be gone by now (a cancelled turn); its own checks say so.
        let _ = write!(
            self.0,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        );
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

/// A model on loopback. A request that offers tools is a turn of the chat, handed to the test;
/// any other (a title) is answered at once.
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
            let Some(body) = body else { continue };
            let turn = ModelTurn(stream);
            if !body.contains("\"tools\":[") {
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
                "BIOROUTER_MODE: {mode}\nBIOROUTER_MAX_TURNS: 100\nextensions:\n  code_execution:\n    enabled: false\n    \
                 type: platform\n    name: code_execution\n    description: ''\n    bundled: \
                 true\n    available_tools: []\n"
            ),
        )
        .expect("config");
        let (host, turns) = scripted_model();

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

        let keyboard = std::fs::File::from(master);
        let mut reader = keyboard.try_clone().expect("reader");
        let screen = Arc::new(Mutex::new(Vec::new()));
        let shown = Arc::clone(&screen);
        std::thread::spawn(move || {
            let mut bytes = [0u8; 4096];
            while let Ok(count @ 1..) = reader.read(&mut bytes) {
                shown.lock().unwrap().extend_from_slice(&bytes[..count]);
            }
        });
        let mut chat = Self {
            child,
            keyboard,
            screen,
            seen: 0,
            turns,
            root,
            calls: 0,
        };
        chat.wait_for(if classic {
            "\x1b[?2004h"
        } else {
            "Send a message"
        });
        chat
    }

    fn press(&mut self, keys: &[u8]) {
        self.keyboard.write_all(keys).expect("press keys");
    }

    /// The arrows in `moves` one by one, as a person presses them, then Enter.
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
}

impl Drop for Chat {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Every way to answer the question `ask` raises in the ordinary chat. `allow` is the arrow keys
/// from Deny to the one time Allow.
fn ordinary_chat(mode: &str, question: &str, allow: &[&str], ask: impl Fn(&Chat, usize) -> Ask) {
    // An answered question is drawn again with a hollow mark.
    let question = &format!("◆  {question}");
    let mut chat = Chat::start(mode, true);
    chat.press(b"go\r");
    let mut turn = chat.next_turn();
    let down_enter = format!("{DOWN}\r");
    let up_enter = format!("{UP}{UP}\r");
    let typed: [&[u8]; 6] = [
        b"",
        ENTER,
        b"\r\r\r",
        down_enter.as_bytes(),
        up_enter.as_bytes(),
        // cliclack's list also moves on h, j, k and l.
        b"look, ok\r",
    ];
    for (n, typed) in typed.into_iter().enumerate() {
        let denied = ask(&chat, 10 + n);
        chat.raise(turn, &denied, typed, question);
        chat.press(ENTER);
        turn = chat.next_turn();
        assert!(
            !(denied.ran)(),
            "Enter alone approved a call, after {typed:?} was typed: {}",
            chat.shown()
        );
        // Halfway, because the sixth refusal in a row is the last call that asks at all.
        if n == 2 {
            let allowed = ask(&chat, 3);
            chat.raise(turn, &allowed, b"", question);
            chat.choose(allow);
            turn = chat.next_turn();
            assert!((allowed.ran)(), "Allow did not run it: {}", chat.shown());
        }
    }

    // Ctrl+C, then Esc: each ends the turn and the chat asks for the next message.
    for (n, key) in [(20, b"\x03"), (21, b"\x1b")] {
        let left = ask(&chat, n);
        chat.raise(turn, &left, b"", question);
        chat.press(key);
        chat.wait_for("\x1b[?2004h");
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
    ordinary_chat("approve", question, &[UP, UP], |chat, n| Ask {
        tool: "developer__shell",
        input: json!({"command": format!("touch ran-{n}")}),
        ran: touches(chat.root.path().join(format!("work/ran-{n}"))),
    });
}

/// A card that says why it asks, so it offers no "Always allow".
#[test]
fn a_tool_call_with_a_warning_in_the_ordinary_chat() {
    ordinary_chat("auto", "Do you allow this tool call?", &[UP], |chat, n| {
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
    ordinary_chat(
        "auto",
        "Do you allow this tool call?",
        &[DOWN],
        |chat, n| {
            // A folder of its own: a refused one stays refused for the turn.
            let folder = chat.root.path().join(format!("outside-{n}"));
            std::fs::create_dir_all(&folder).expect("outside folder");
            let file = folder.join("ran.txt");
            Ask {
                tool: "developer__text_editor",
                input: json!({"command": "write", "path": file, "file_text": "ran"}),
                ran: touches(file),
            }
        },
    );
}

/// Raising the turn limit asks; every raise here is above the last.
#[test]
fn a_settings_card_in_the_ordinary_chat() {
    ordinary_chat("auto", "Make this change?", &[UP], |chat, n| {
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

/// The full screen chat at a real terminal: Enter alone denies, and the arrows still allow.
#[test]
fn a_tool_call_in_the_full_screen_chat() {
    let mut chat = Chat::start("approve", false);
    chat.press(b"go\r");
    let mut turn = chat.next_turn();
    let answers: [(&[&str], bool); 2] = [(&[], false), (&[UP, UP], true)];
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
    }
}
