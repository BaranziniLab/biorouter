//! A question a tool waits on, asked in the transcript and answered in the message box.
//!
//! The turn keeps running around it, so the box, the panes, the mouse and dictation work as they do
//! for any message. What a reply means is decided by [`Asking`], the same as in the classic session.
use super::app::App;
use super::{close_child, Style};
use crate::session::elicitation::{deliver, Asking, Delivery, Reply, Request, ENDED, UNSENT};
use biorouter::action_required_manager::ActionRequiredManager;
use biorouter::conversation::Conversation;
use biorouter::session::SessionManager;
use serde_json::Value;
use std::collections::VecDeque;

struct Open {
    id: String,
    asking: Asking,
}

/// The questions waiting for the person, the first of which is on screen.
#[derive(Default)]
pub struct Questions {
    open: VecDeque<Open>,
    /// What stood in the message box when the first one arrived. It comes back after the last.
    draft: String,
}

impl Questions {
    pub fn asking(&self) -> Option<&Asking> {
        self.open.front().map(|open| &open.asking)
    }
}

/// Where an answer goes.
pub struct Chat<'a> {
    pub store: &'a SessionManager,
    pub session_id: &'a str,
    pub messages: &'a mut Conversation,
}

pub fn open(app: &mut App, request: &Request) {
    app.questions.open.push_back(Open {
        id: request.id.clone(),
        asking: Asking::new(request),
    });
    if app.questions.open.len() > 1 {
        return;
    }
    // It is asked in this chat, so this chat is what shows.
    close_child(app);
    app.subagents.focused = false;
    app.decisions = None;
    app.thinking = None;
    app.questions.draft = std::mem::take(&mut app.input);
    app.clear_input();
    introduce(app);
}

fn introduce(app: &mut App) {
    if let Some(open) = app.questions.open.front() {
        let intro = open.asking.intro.clone();
        if !intro.is_empty() {
            app.push_blank();
            print(app, &intro);
        }
        ask_part(app);
    }
}

/// Print the part to answer now. `false` when each has been answered.
fn ask_part(app: &mut App) -> bool {
    let open = app.questions.open.front_mut();
    let Some(part) = open.and_then(|open| open.asking.part()) else {
        return false;
    };
    app.push_blank();
    print(app, &part);
    true
}

fn print(app: &mut App, text: &str) {
    for line in text.lines() {
        app.push_raw(line, Style::default());
    }
}

/// Take what was typed as the answer to the question on screen.
pub async fn reply(app: &mut App, chat: Chat<'_>, line: &str) {
    let Some(open) = app.questions.open.front_mut() else {
        return;
    };
    match open.asking.reply(line) {
        Reply::Again(instead) => app.push_note(&instead),
        Reply::Skipped => skip(app, chat).await,
        Reply::Took(taken) => {
            let shown = taken.as_deref().unwrap_or(line.trim());
            if !shown.is_empty() {
                app.push_user(shown);
            }
            if ask_part(app) {
                return;
            }
            let answer = app.questions.asking().map(Asking::answer);
            match answer {
                Some(Ok(data)) => end(app, chat, Some(data)).await,
                Some(Err(problem)) => {
                    app.push_note(&problem);
                    skip(app, chat).await;
                }
                None => {}
            }
        }
    }
}

/// Skip the whole question. The turn goes on.
pub async fn skip(app: &mut App, chat: Chat<'_>) {
    app.push_note("Skipped.");
    end(app, chat, None).await;
}

async fn end(app: &mut App, chat: Chat<'_>, answer: Option<Value>) {
    let Some(Open { id, asking }) = app.questions.open.pop_front() else {
        return;
    };
    let answered = answer.is_some();
    match deliver(chat.store, chat.session_id, chat.messages, &id, answer).await {
        Delivery::Late if answered => {
            let words = asking.words();
            if words.is_empty() {
                app.push_note(UNSENT);
            } else {
                app.push_note(ENDED);
                app.queued.push_back(words);
            }
        }
        Delivery::Failed(problem) => {
            app.push_error(&format!("The answer was not sent: {problem}"));
        }
        Delivery::Late | Delivery::Delivered => {}
    }
    next(app);
}

/// Take the question down when it ended without its answer. What was typed for it stays in the box,
/// as a message to send.
pub fn sweep(app: &mut App) {
    let questions = ActionRequiredManager::global();
    let on_screen = app.questions.open.front().map(|open| open.id.clone());
    app.questions
        .open
        .retain(|open| Some(&open.id) == on_screen.as_ref() || questions.is_waiting(&open.id));
    if on_screen.is_some_and(|id| !questions.is_waiting(&id)) {
        app.push_note("The question has ended. You can still answer in a message.");
        take_down(app);
    }
}

fn take_down(app: &mut App) {
    let Some(open) = app.questions.open.pop_front() else {
        return;
    };
    let typed = [
        open.asking.words(),
        std::mem::take(&mut app.input),
        std::mem::take(&mut app.questions.draft),
    ];
    let typed: Vec<String> = typed.into_iter().filter(|part| !part.is_empty()).collect();
    app.questions.draft = typed.join("\n");
    next(app);
}

/// The turn is over, and its questions with it.
pub fn close(app: &mut App) {
    while app.questions.asking().is_some() {
        app.questions.open.truncate(1);
        take_down(app);
    }
}

fn next(app: &mut App) {
    if app.questions.open.is_empty() {
        let draft = std::mem::take(&mut app.questions.draft);
        app.set_input(draft);
        app.thinking = Some(crate::session::thinking::get_random_thinking_message().to_string());
    } else {
        introduce(app);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{draw, hint_text, on_key_streaming, StatusInfo, StreamAction};
    use super::*;
    use crate::session::elicitation::tests::{asks, STAGES};
    use biorouter::session::session_manager::SessionType;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::time::Duration;

    const FORM: &str = r#"root = Form("Cut", [
        {name:"w", label:"Width", type:"number", value:7, min:3, max:12, unit:"in"},
        {name:"names", label:"Name the genes", type:"boolean", value:false}
    ])"#;

    fn screen(app: &mut App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(72, 26)).unwrap();
        terminal.draw(|frame| draw(frame, app)).unwrap();
        let buffer = terminal.backend().buffer();
        let lines = (0..26).map(|y| {
            let line: String = (0..72).map(|x| buffer[(x, y)].symbol()).collect();
            line.trim_end().to_owned()
        });
        lines.collect::<Vec<_>>().join("\n")
    }

    /// Type `line` and press Enter, as the person does, and answer with it.
    async fn say(app: &mut App, store: &SessionManager, chat: &str, line: &str) {
        for c in line.chars() {
            press(app, KeyCode::Char(c));
        }
        let StreamAction::Answer(answer) = press(app, KeyCode::Enter) else {
            panic!("the line was not an answer");
        };
        let mut messages = Conversation::default();
        let chat = Chat {
            store,
            session_id: chat,
            messages: &mut messages,
        };
        reply(app, chat, &answer.unwrap()).await;
    }

    fn press(app: &mut App, key: KeyCode) -> StreamAction {
        on_key_streaming(app, KeyEvent::new(key, KeyModifiers::NONE))
    }

    /// Ask `express` in a chat of its own, let `answer` reply, and return what the tool got.
    async fn asked<F>(app: &mut App, express: &str, answer: F) -> Option<Value>
    where
        F: AsyncFnOnce(&mut App, &SessionManager, &str),
    {
        let tmp = tempfile::tempdir().unwrap();
        let store = SessionManager::new(tmp.path().to_path_buf());
        let chat = store.create_session(tmp.path().into(), "Synthetic".into(), SessionType::User);
        let chat = chat.await.unwrap().id;
        let mut request = asks("Which patients next?", express);
        let questions = ActionRequiredManager::global();
        let waiting = questions.request_and_wait(
            request.message.clone(),
            request.schema.clone(),
            Duration::from_secs(30),
            Some(&chat),
        );
        let answering = async {
            questions.request_arrived(&chat).await;
            let sent = questions.drain_requests(&chat);
            request.id = Request::find(&sent[0]).unwrap().id;
            open(app, &request);
            answer(app, &store, &chat).await;
        };
        tokio::join!(waiting, answering).0.unwrap()
    }

    #[tokio::test]
    async fn a_question_is_asked_in_the_transcript_and_answered_in_the_box() {
        let mut app = App::new(StatusInfo::default());
        app.set_input("and then plot".into());
        let got = asked(&mut app, STAGES, async |app, store, chat| {
            let shown = screen(app);
            assert!(shown.contains("Which patients next?\n"), "{shown}");
            assert!(shown.contains("2. Stage III"), "{shown}");
            assert!(shown.contains("❯ Type an answer…"), "{shown}");
            assert!(hint_text(app, 72).contains("s skips · ^C stop"));
            say(app, store, chat, "").await;
            assert!(screen(app).contains("Type an answer, or s to skip."));
            say(app, store, chat, "2").await;
        })
        .await;
        assert_eq!(
            got.unwrap().as_object().unwrap().values().next().unwrap(),
            "Stage III"
        );
        let shown = screen(&mut app);
        assert!(shown.contains("2 → Stage III"), "{shown}");
        assert!(
            shown.contains("❯ and then plot"),
            "the draft is back: {shown}"
        );
        assert!(app.history.is_empty() && app.queued.is_empty());
        assert!(app.thinking.is_some());
    }

    #[tokio::test]
    async fn a_form_is_asked_one_field_at_a_time_and_enter_keeps_what_it_shows() {
        let mut app = App::new(StatusInfo::default());
        let got = asked(&mut app, FORM, async |app, store, chat| {
            let shown = screen(app);
            assert!(shown.contains("Width, 3 to 12 in, now 7 in"), "{shown}");
            assert!(!shown.contains("Name the genes"), "{shown}");
            assert!(hint_text(app, 72).starts_with("↵ keeps the value shown"));
            say(app, store, chat, "").await;
            assert!(screen(app).contains("Name the genes, yes or no, now No"));
            say(app, store, chat, "y").await;
        })
        .await;
        assert_eq!(
            got,
            Some(serde_json::json!({ "w": "7 in", "names": "Yes" }))
        );
        assert!(screen(&mut app).contains("y → Yes"));
    }

    #[tokio::test]
    async fn s_and_esc_skip_and_ctrl_c_still_stops_the_turn() {
        for by_key in [false, true] {
            let mut app = App::new(StatusInfo::default());
            let got = asked(&mut app, STAGES, async |app, store, chat| {
                if by_key {
                    assert!(matches!(
                        press(app, KeyCode::Esc),
                        StreamAction::Answer(None)
                    ));
                    let mut messages = Conversation::default();
                    let messages = &mut messages;
                    let session_id = chat;
                    skip(
                        app,
                        Chat {
                            store,
                            session_id,
                            messages,
                        },
                    )
                    .await;
                } else {
                    say(app, store, chat, "s").await;
                }
            })
            .await;
            assert_eq!(got, None);
            assert!(screen(&mut app).contains("Skipped."));
            assert!(app.questions.asking().is_none());
        }
        let mut app = App::new(StatusInfo::default());
        open(&mut app, &asks("Which patients next?", STAGES));
        let stop = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(matches!(
            on_key_streaming(&mut app, stop),
            StreamAction::Cancel
        ));
    }

    /// Nothing typed is lost when the question ends first: an answer goes as a message, and a line
    /// still being written stays in the box.
    #[tokio::test]
    async fn a_question_that_ended_gives_its_words_back() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SessionManager::new(tmp.path().to_path_buf());
        let mut app = App::new(StatusInfo::default());
        open(&mut app, &asks("Which patients next?", STAGES));
        say(&mut app, &store, "20261215_1", "2").await;
        assert_eq!(app.queued, ["Stage III"]);

        let mut app = App::new(StatusInfo::default());
        app.set_input("and then plot".into());
        open(&mut app, &asks("Cut", FORM));
        say(&mut app, &store, "20261215_1", "9").await;
        press(&mut app, KeyCode::Char('y'));
        sweep(&mut app);
        assert!(app.questions.asking().is_none());
        assert_eq!(app.input, "Width: 9 in\ny\nand then plot");
        assert!(screen(&mut app).contains("You can still answer in a message."));
    }

    #[test]
    fn a_second_question_waits_its_turn_and_the_end_of_the_turn_closes_both() {
        let mut app = App::new(StatusInfo::default());
        app.set_input("draft".into());
        open(&mut app, &asks("Which patients next?", STAGES));
        open(&mut app, &asks("Cut", FORM));
        let shown = screen(&mut app);
        assert!(
            shown.contains("2. Stage III") && !shown.contains("Width"),
            "{shown}"
        );
        close(&mut app);
        assert!(app.questions.asking().is_none());
        assert_eq!(app.input, "draft");
    }
}
