//! A question a tool asks while it waits, taken at the terminal one part at a time.
//!
//! The classic session reads a line for each part, the TUI takes it in the message box, and a chat
//! on a shared daemon reads it in its own prompt. What is printed and what a reply means is decided
//! here for all three: a number, several numbers, a label or the person's own words, an empty line
//! for the value that is shown, and `s` to skip.
use biorouter::action_required_manager::{
    ActionRequiredManager, ElicitationClaimRefusal, ElicitationOutcome,
};
use biorouter::conversation::message::{ActionRequiredData, Message, MessageContent};
use biorouter::conversation::Conversation;
use biorouter::elicitation_answer::{answer_problem, field_choices, field_problem, label};
use biorouter::pending_user_action::ResolveOutcome;
use biorouter::session::SessionManager;
use biorouter_mcp::a2ui::answer::{self, PlainAsk};
use biorouter_mcp::a2ui::summarize_around;
use biorouter_mcp::untrusted_text::plain_text;
use console::style;
use serde_json::{Map, Value};
use std::io::{self, BufRead, Write};

/// A question as the chat carries it.
#[derive(Debug, Clone)]
pub struct Request {
    pub id: String,
    pub message: String,
    pub schema: Value,
    /// The view of a question Biorouter's own A2UI extension asks.
    pub surface: Option<Value>,
    /// The extension that asks.
    pub server: Option<String>,
}

impl Request {
    pub fn find(message: &Message) -> Option<Self> {
        message.content.iter().find_map(|content| match content {
            MessageContent::ActionRequired(action) => Self::of(&action.data),
            _ => None,
        })
    }

    pub fn of(action: &ActionRequiredData) -> Option<Self> {
        let ActionRequiredData::Elicitation {
            id,
            message,
            requested_schema,
            surface,
            server,
        } = action
        else {
            return None;
        };
        Some(Self {
            id: id.clone(),
            message: message.clone(),
            schema: requested_schema.clone(),
            surface: surface.clone(),
            server: server.clone(),
        })
    }
}

/// One question, or one field of a form.
enum Part {
    /// Asked by Biorouter's own extension. The answer is words.
    Words(PlainAsk),
    /// A field of another extension's form. The answer is a value of the field's type.
    Field {
        name: String,
        field: Value,
        required: bool,
    },
    /// The form has no fields, so its message is a yes or no.
    Confirm,
}

/// What a reply did.
#[derive(Debug, PartialEq)]
pub enum Reply {
    /// It answers the part, and the next one can be asked. With what it was taken as, when that is
    /// not what was typed.
    Took(Option<String>),
    /// It does not answer the part. What to type instead.
    Again(String),
    /// The whole question is skipped.
    Skipped,
}

/// A question being answered.
pub struct Asking {
    schema: Value,
    parts: Vec<Part>,
    said: Map<String, Value>,
    at: usize,
    /// What stands above the first part: the rest of the view, and who asks.
    pub intro: String,
}

impl Asking {
    pub fn new(request: &Request) -> Self {
        let surface = request.surface.as_ref().and_then(Value::as_array);
        let asks = surface.map(|surface| answer::plain(surface));
        let message = plain_text(&request.message, true);
        let (intro, parts) = match asks.filter(|asks| !asks.is_empty()) {
            Some(asks) => {
                let mut intro = summarize_around(surface.map_or(&[], Vec::as_slice));
                // One question says itself what it asks.
                if !matches!(&asks[..], [one] if one.label == message) {
                    if !intro.is_empty() {
                        intro.push('\n');
                    }
                    intro.push_str(&message);
                }
                (intro, asks.into_iter().map(Part::Words).collect())
            }
            None => {
                let who = request.server.as_deref().unwrap_or("An extension");
                let intro = format!("{} asks: {message}", plain_text(who, false));
                (intro, fields(&request.schema))
            }
        };
        Self {
            schema: request.schema.clone(),
            parts,
            said: Map::new(),
            at: 0,
            intro,
        }
    }

    /// The part to ask now, or `None` once each has been asked.
    pub fn part(&mut self) -> Option<String> {
        while let Some(Part::Words(ask)) = self.parts.get(self.at) {
            if ask.applies(&self.said) {
                break;
            }
            self.at += 1;
        }
        Some(match self.parts.get(self.at)? {
            Part::Words(ask) => ask.text.clone(),
            Part::Field {
                name,
                field,
                required,
            } => field_text(name, field, *required),
            Part::Confirm => "Go on, yes or no".into(),
        })
    }

    /// What an empty reply to the part asked now does.
    pub fn empty(&self) -> Empty {
        let (shown, required) = match self.parts.get(self.at) {
            Some(Part::Words(ask)) => (ask.suggested.is_some(), ask.required),
            Some(Part::Field {
                field, required, ..
            }) => (!field["default"].is_null(), *required),
            Some(Part::Confirm) | None => (false, true),
        };
        match (shown, required) {
            (true, _) => Empty::Keeps,
            (false, false) => Empty::LeavesOut,
            (false, true) => Empty::AsksAgain,
        }
    }

    /// The keys that are not answers, in one line.
    pub fn keys(&self) -> &'static str {
        match self.empty() {
            Empty::Keeps => "Enter keeps the value shown, s skips",
            Empty::LeavesOut => "Enter leaves it out, s skips",
            Empty::AsksAgain => "s skips",
        }
    }

    pub fn reply(&mut self, line: &str) -> Reply {
        let line = line.trim();
        let (name, taken) = match self.parts.get(self.at) {
            None => return Reply::Took(None),
            Some(Part::Words(ask)) => (ask.name.clone(), words_for(ask, line)),
            Some(Part::Field {
                name,
                field,
                required,
            }) => (name.clone(), value_for(name, field, *required, line)),
            Some(Part::Confirm) => match line.to_lowercase().as_str() {
                "y" | "yes" => (String::new(), Ok(Some((Value::Null, String::new())))),
                "n" | "no" | "s" => return Reply::Skipped,
                _ => return Reply::Again("Answer yes or no.".into()),
            },
        };
        let (value, shown) = match taken {
            Ok(Some(taken)) => taken,
            Ok(None) => return Reply::Skipped,
            Err(instead) => return Reply::Again(instead),
        };
        if !value.is_null() {
            self.said.insert(name, value);
        }
        self.at += 1;
        Reply::Took(took(line, &shown))
    }

    /// The whole answer, checked against the whole form as it is checked again on delivery. A rule
    /// that spans fields, or a default that does not fit, is said here at the terminal.
    pub fn answer(&self) -> Result<Value, String> {
        let answer = Value::Object(self.said.clone());
        match answer_problem(&self.schema, &answer) {
            Some(problem) => Err(problem),
            None => Ok(answer),
        }
    }

    /// The answers so far as the words of a message, for a question that stopped waiting. Empty for
    /// another extension's form: what was typed for it was not written to the model.
    pub fn words(&self) -> String {
        let asks: Vec<PlainAsk> = self
            .parts
            .iter()
            .filter_map(|part| match part {
                Part::Words(ask) => Some(ask.clone()),
                Part::Field { .. } | Part::Confirm => None,
            })
            .collect();
        answer::answer(&asks, &self.said)
    }
}

/// See [`Asking::empty`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Empty {
    Keeps,
    LeavesOut,
    AsksAgain,
}

/// `2 → Leave both out`. Nothing when the reply already says it.
pub fn took(line: &str, words: &str) -> Option<String> {
    let words = words.replace('\n', "; ");
    (!line.is_empty() && !words.is_empty() && plain_text(line, false) != words)
        .then(|| format!("{line} → {words}"))
}

/// A value for the answer and the words it is shown as. `Ok(None)` skips the question, and `Err` is
/// what to type instead.
type Taken = Result<Option<(Value, String)>, String>;

const NEEDS_AN_ANSWER: &str = "Type an answer, or s to skip.";

fn skips(line: &str) -> bool {
    line.eq_ignore_ascii_case("s")
}

fn words_for(ask: &PlainAsk, line: &str) -> Taken {
    let words = answer::words(ask, line);
    // An answer named "S" is an answer.
    if skips(line) && !(ask.picks() && words.is_some()) {
        return Ok(None);
    }
    let words = if line.is_empty() {
        match &ask.suggested {
            Some(shown) => shown.clone(),
            None if ask.required => return Err(NEEDS_AN_ANSWER.into()),
            None => return Ok(Some((Value::Null, String::new()))),
        }
    } else {
        match words {
            Some(words) => words,
            None if ask.open() => plain_text(line, false),
            None => {
                let asked = ask.text.lines().next().unwrap_or_default();
                return Err(format!("That does not fit. {asked}"));
            }
        }
    };
    Ok(Some((Value::from(words.clone()), words)))
}

fn value_for(name: &str, field: &Value, required: bool, line: &str) -> Taken {
    let choices = field_choices(field).or_else(|| field_choices(&field["items"]));
    let picks = |line: &str| {
        choices
            .as_deref()
            .is_some_and(|all| pick(all, line).is_some())
    };
    if skips(line) && !picks(line) {
        return Ok(None);
    }
    if line.is_empty() {
        return match field.get("default").filter(|value| !value.is_null()) {
            Some(shown) => Ok(Some((shown.clone(), String::new()))),
            None if required => Err(NEEDS_AN_ANSWER.into()),
            None => Ok(Some((Value::Null, String::new()))),
        };
    }
    let (value, shown) = read_value(field, choices.as_deref(), line)?;
    match field_problem(name, field, &value) {
        Some(problem) => Err(problem),
        None => Ok(Some((value, shown))),
    }
}

/// The choice a reply names by its value, its label or its number.
fn pick<'a>(choices: &'a [(Value, String)], line: &str) -> Option<&'a (Value, String)> {
    let line = line.trim();
    choices
        .iter()
        .find(|(value, _)| as_text(value) == line)
        .or_else(|| {
            choices
                .iter()
                .find(|(_, shown)| shown.to_lowercase() == line.to_lowercase())
        })
        .or_else(|| choices.get(line.parse::<usize>().ok()?.checked_sub(1)?))
}

fn read_value(
    field: &Value,
    choices: Option<&[(Value, String)]>,
    line: &str,
) -> Result<(Value, String), String> {
    let kind = field.get("type").and_then(Value::as_str);
    if let Some(choices) = choices {
        let many = kind == Some("array");
        let parts = line
            .split([',', ';'])
            .filter(|part| !part.trim().is_empty());
        let picked: Option<Vec<_>> = match pick(choices, line) {
            Some(one) => Some(vec![one]),
            None if many => parts.map(|part| pick(choices, part)).collect(),
            None => None,
        };
        let Some(picked) = picked.filter(|picked| !picked.is_empty()) else {
            return Err("Choose from the list, by number or by name.".into());
        };
        let shown: Vec<&str> = picked.iter().map(|(_, shown)| shown.as_str()).collect();
        let mut values = picked.iter().map(|(value, _)| value.clone());
        let value = if many {
            values.collect()
        } else {
            values.next().unwrap_or_default()
        };
        return Ok((value, shown.join(", ")));
    }
    let value = match kind {
        Some("boolean") => match line.to_lowercase().as_str() {
            "true" | "yes" | "y" | "1" => Value::Bool(true),
            "false" | "no" | "n" | "0" => Value::Bool(false),
            _ => return Err("Answer yes or no.".into()),
        },
        Some("integer") => line
            .parse::<i64>()
            .map(Value::from)
            .map_err(|_| "Enter a whole number.")?,
        Some("number") => line
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .ok_or("Enter a number.")?,
        _ => Value::from(line),
    };
    let shown = match &value {
        Value::Bool(yes) => yes_or_no(*yes).to_owned(),
        _ => line.to_owned(),
    };
    Ok((value, shown))
}

fn yes_or_no(yes: bool) -> &'static str {
    if yes {
        "Yes"
    } else {
        "No"
    }
}

fn as_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(yes) => yes.to_string(),
        other => other.to_string(),
    }
}

fn fields(schema: &Value) -> Vec<Part> {
    let required = schema["required"].as_array();
    let is_required = |name: &str| {
        required.is_some_and(|names| names.iter().any(|one| one.as_str() == Some(name)))
    };
    let properties = schema["properties"].as_object().into_iter().flatten();
    let fields: Vec<Part> = properties
        .map(|(name, field)| Part::Field {
            name: name.clone(),
            field: field.clone(),
            required: is_required(name),
        })
        .collect();
    if fields.is_empty() {
        vec![Part::Confirm]
    } else {
        fields
    }
}

/// A field in the shape a question of Biorouter's own has: what it is, what fits, what it holds,
/// then its numbered choices.
fn field_text(name: &str, field: &Value, required: bool) -> String {
    let choices = field_choices(field).or_else(|| field_choices(&field["items"]));
    let mut first = label(name, field);
    let bound = |key: &str| field.get(key).filter(|value| value.is_number());
    match field["type"].as_str() {
        _ if choices.is_some() => {}
        Some("boolean") => first.push_str(", yes or no"),
        Some(kind @ ("integer" | "number")) => match (bound("minimum"), bound("maximum")) {
            (Some(min), Some(max)) => first.push_str(&format!(", {min} to {max}")),
            (Some(min), None) => first.push_str(&format!(", {min} or more")),
            (None, Some(max)) => first.push_str(&format!(", {max} or less")),
            (None, None) if kind == "integer" => first.push_str(", a whole number"),
            (None, None) => first.push_str(", a number"),
        },
        _ => {}
    }
    match field.get("default").filter(|value| !value.is_null()) {
        Some(default) => {
            let one = |value: &Value| {
                let all = choices.as_deref().unwrap_or_default();
                let chosen = all.iter().find(|(choice, _)| choice == value);
                match (chosen, value) {
                    (Some((_, shown)), _) => shown.clone(),
                    (None, Value::Bool(yes)) => yes_or_no(*yes).to_owned(),
                    (None, value) => plain_text(&as_text(value), false),
                }
            };
            let shown: Vec<String> = match default {
                Value::Array(many) => many.iter().map(one).collect(),
                value => vec![one(value)],
            };
            first.push_str(&format!(", now {}", shown.join(", ")));
        }
        None if required => first.push_str(", required"),
        None => {}
    }
    let mut lines = vec![first];
    if let Some(about) = field["description"].as_str() {
        lines.push(plain_text(about, false));
    }
    for (at, (_, shown)) in choices.iter().flatten().enumerate() {
        lines.push(format!("{}. {shown}", at + 1));
    }
    if field["type"] == "array" && choices.is_some() {
        lines.push("Choose one or more.".into());
    }
    lines.join("\n")
}

/// How a question at the terminal ended.
#[derive(Debug, PartialEq)]
pub enum Ended {
    Answered(Value),
    Skipped,
    /// Ctrl+C, or the end of the input.
    Stopped,
}

/// Ask every part in a terminal that reads a line at a time.
///
/// All of it is written to **stderr**: stdout may be a structured `--output-format json` or
/// `stream-json` document, and prompt text printed there would corrupt it (#40).
pub fn ask(
    asking: &mut Asking,
    mut read: impl FnMut() -> io::Result<Option<String>>,
    out: &mut impl Write,
) -> io::Result<Ended> {
    if !asking.intro.is_empty() {
        writeln!(out, "\n{}", asking.intro)?;
    }
    let mut said = "";
    while let Some(part) = asking.part() {
        let keys = asking.keys();
        writeln!(out, "\n{part}")?;
        if keys != std::mem::replace(&mut said, keys) {
            writeln!(out, "{}", style(keys).for_stderr().dim())?;
        }
        loop {
            write!(out, "{} ", style(">").for_stderr().cyan())?;
            out.flush()?;
            let Some(line) = read()? else {
                return Ok(Ended::Stopped);
            };
            match asking.reply(&line) {
                Reply::Took(taken) => {
                    if let Some(taken) = taken {
                        writeln!(out, "{}", style(taken).for_stderr().dim())?;
                    }
                    break;
                }
                Reply::Again(instead) => writeln!(out, "{}", style(instead).for_stderr().yellow())?,
                Reply::Skipped => return Ok(Ended::Skipped),
            }
        }
    }
    writeln!(out)?;
    match asking.answer() {
        Ok(answer) => Ok(Ended::Answered(answer)),
        Err(problem) => {
            writeln!(out, "{}", style(problem).for_stderr().yellow())?;
            Ok(Ended::Skipped)
        }
    }
}

/// A line of the person's, or `None` for Ctrl+C and the end of the input.
pub fn read_line() -> io::Result<Option<String>> {
    let mut line = String::new();
    match io::stdin().lock().read_line(&mut line) {
        Ok(0) => Ok(None),
        Ok(_) => Ok(Some(line.trim().to_string())),
        Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(None),
        Err(e) => Err(e),
    }
}

/// Said when an answer arrives after its question ended, before its words go as a message.
pub const ENDED: &str = "The question had ended, so your answer goes as a message.";

/// The same for another extension's form, whose values mean nothing in a message.
pub const UNSENT: &str = "The question had ended, so the answer was not sent.";

/// What became of an answer.
#[derive(Debug, PartialEq)]
pub enum Delivery {
    Delivered,
    /// The question stopped waiting before its answer arrived.
    Late,
    /// The answer was not recorded, so it was not sent.
    Failed(String),
}

/// Record an answer, or a skip (`None`), in the chat and hand it to the waiting call, as the desktop
/// does it: the values for the model, then the words the chat shows.
///
/// Not through `Agent::reply`, whose task guards would end the running turn's Biorouter Copilot and
/// browser grants for what is only an answer inside that turn.
pub async fn deliver(
    store: &SessionManager,
    session_id: &str,
    messages: &mut Conversation,
    id: &str,
    data: Option<Value>,
) -> Delivery {
    let questions = ActionRequiredManager::global();
    let claim = match questions.claim_ordinary_elicitation(session_id, id, data.as_ref()) {
        Ok(claim) if !claim.is_closed() => claim,
        Ok(_) | Err(ElicitationClaimRefusal::Unknown) => return Delivery::Late,
        Err(ElicitationClaimRefusal::Invalid(problem)) => {
            let _ = questions.submit_cancellation(session_id, id.into()).await;
            return Delivery::Failed(problem);
        }
    };
    let words = data.as_ref().map(|data| claim.readable(data));
    let stored = data.clone().unwrap_or_default();
    let mut response = Message::user()
        .with_content(MessageContent::action_required_elicitation_response(
            id, stored,
        ))
        .agent_only();
    // Dropping the claim ends the waiting call without the answer: what the chat does not record is
    // not delivered.
    if let Err(error) = store
        .add_message_adopting_uid(session_id, &mut response)
        .await
    {
        return Delivery::Failed(error.to_string());
    }
    messages.push(response);
    if let Some(words) = words.filter(|words| !words.is_empty() && !claim.is_closed()) {
        let mut shown = Message::user().with_text(words).user_only();
        match store.add_message_adopting_uid(session_id, &mut shown).await {
            Ok(_) => messages.push(shown),
            Err(error) => tracing::warn!("an answer's words were not stored: {error}"),
        }
    }
    let outcome = data.map_or(ElicitationOutcome::Skipped, ElicitationOutcome::Answered);
    if claim.finish(outcome) == ResolveOutcome::Delivered {
        Delivery::Delivered
    } else {
        Delivery::Late
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use biorouter_mcp::a2ui::compile_express;
    use serde_json::json;

    /// What a waiting question of Biorouter's own carries.
    pub(crate) fn asks(message: &str, express: &str) -> Request {
        let surface = compile_express(express).expect("a valid view");
        let names = answer::plain(&surface).into_iter().map(|ask| ask.name);
        let fields: Map<String, Value> = names
            .map(|name| (name, json!({ "type": "string" })))
            .collect();
        Request {
            id: "synthetic".into(),
            message: message.into(),
            schema: json!({ "type": "object", "properties": fields }),
            surface: Some(surface.into()),
            server: None,
        }
    }

    fn extension(schema: Value) -> Request {
        Request {
            id: "synthetic".into(),
            message: "Pick a run".into(),
            schema,
            surface: None,
            server: Some("cohorts".into()),
        }
    }

    pub(crate) const STAGES: &str =
        r#"root = Question("Which patients next?", ["Stage II", "Stage III", "Both"])"#;
    const GENES: &str = r#"root = Question("Which genes?", ["HBB", "EPAS1", "EGLN1"], many=true)"#;
    const FORM: &str = r#"root = Form("Cut", [
        {name:"p", label:"Significance level", type:"choice", closed:true, value:0.05, options:[0.05,0.01]},
        {name:"w", label:"Width", type:"number", value:7, min:3, max:12, unit:"in"},
        {name:"names", label:"Name the genes", type:"boolean", value:false},
        {name:"which", label:"Genes", type:"text", when:{name:"names", is:true}}
    ])"#;

    fn took_as(words: &str) -> Reply {
        Reply::Took(Some(words.into()))
    }

    #[test]
    fn a_question_takes_a_number_several_a_label_and_the_persons_own_words() {
        let one = |line: &str| {
            let mut asking = Asking::new(&asks("Which patients next?", STAGES));
            assert!(asking.part().is_some());
            let reply = asking.reply(line);
            assert!(asking.part().is_none(), "{line}");
            let words = asking.answer().unwrap();
            let words = words.as_object().unwrap().values().next().cloned();
            (reply, words.unwrap_or_default())
        };
        assert_eq!(one("2"), (took_as("2 → Stage III"), json!("Stage III")));
        assert_eq!(one("stage iii").1, json!("Stage III"));
        assert_eq!(one("Both"), (Reply::Took(None), json!("Both")));
        // Not one of the answers, so it is the person's own.
        assert_eq!(
            one("only the men"),
            (Reply::Took(None), json!("only the men"))
        );
        assert_eq!(one("7"), (Reply::Took(None), json!("7")));

        let mut genes = Asking::new(&asks("Which genes?", GENES));
        assert!(genes.part().unwrap().ends_with("or write your own answer."));
        assert_eq!(genes.reply("1,3"), took_as("1,3 → HBB, EGLN1"));
        assert_eq!(genes.words(), "HBB, EGLN1");
    }

    #[test]
    fn an_empty_line_never_answers_a_question() {
        for view in [STAGES, GENES] {
            let mut asking = Asking::new(&asks("Which?", view));
            let part = asking.part();
            assert_eq!(asking.reply("  "), Reply::Again(NEEDS_AN_ANSWER.into()));
            assert_eq!(asking.part(), part, "it is still asked");
            assert_eq!(asking.keys(), "s skips");
        }
    }

    #[test]
    fn enter_keeps_the_value_a_form_shows_and_a_field_that_does_not_apply_is_passed_over() {
        let mut asking = Asking::new(&asks("Cut", FORM));
        assert_eq!(asking.intro, "Cut");
        assert_eq!(
            asking.part().unwrap(),
            "Significance level, now 0.05\n1. 0.05\n2. 0.01"
        );
        // The list is closed, so anything else is asked again.
        assert_eq!(
            asking.reply("0.2"),
            Reply::Again("That does not fit. Significance level, now 0.05".into())
        );
        assert_eq!(asking.reply("2"), took_as("2 → 0.01"));
        assert_eq!(asking.part().unwrap(), "Width, 3 to 12 in, now 7 in");
        assert_eq!(asking.reply(""), Reply::Took(None));
        assert_eq!(asking.part().unwrap(), "Name the genes, yes or no, now No");
        assert_eq!(asking.reply(""), Reply::Took(None));
        assert_eq!(asking.part(), None, "Genes is only for yes");
        assert_eq!(
            asking.answer().unwrap(),
            json!({ "p": "0.01", "w": "7 in", "names": "No" })
        );
        assert_eq!(
            asking.words(),
            "Significance level: 0.01\nWidth: 7 in\nName the genes: No"
        );
    }

    #[test]
    fn s_skips_unless_it_is_an_answer() {
        for view in [STAGES, GENES, FORM] {
            let mut asking = Asking::new(&asks("Which?", view));
            asking.part();
            assert_eq!(asking.reply("S"), Reply::Skipped);
        }
        let phases = r#"root = Question("Which cell cycle phase?", ["G1", "S", "M"])"#;
        let mut asking = Asking::new(&asks("Which cell cycle phase?", phases));
        assert_eq!(asking.reply("s"), took_as("s → S"));
    }

    /// The rest of the view stands above the first question, once, and the question's own words are
    /// not said twice.
    #[test]
    fn a_question_is_said_once_with_what_stands_beside_it() {
        assert_eq!(Asking::new(&asks("Which patients next?", STAGES)).intro, "");
        let beside = r#"root = Column([note, ask])
note = Text("Stage III has [12] samples.")
ask = Question("Which patients next?", ["Stage II", "Stage III"])"#;
        let mut asking = Asking::new(&asks("Which patients next?", beside));
        assert_eq!(asking.intro, "Stage III has [12] samples.");
        assert!(asking
            .part()
            .unwrap()
            .starts_with("Which patients next?\n1. "));
    }

    fn cohort() -> Value {
        json!({
            "type": "string",
            "oneOf": [
                { "const": "discovery", "title": "Discovery" },
                { "const": "replication", "title": "Replication" }
            ]
        })
    }

    fn field(field: Value, line: &str) -> Result<Value, String> {
        let schema = json!({ "type": "object", "properties": { "it": field } });
        let mut asking = Asking::new(&extension(schema));
        match asking.reply(line) {
            Reply::Took(_) => Ok(asking.answer().unwrap()["it"].clone()),
            Reply::Again(instead) => Err(instead),
            Reply::Skipped => Err("skipped".into()),
        }
    }

    /// A typed value outside a field's choices used to be passed through as text and reach the
    /// extension as `accept`. It is refused with what to type instead.
    #[test]
    fn another_extensions_choice_takes_its_value_its_label_or_its_number() {
        for typed in ["discovery", "Discovery", "1"] {
            assert_eq!(field(cohort(), typed), Ok(json!("discovery")), "{typed}");
        }
        for typed in ["everyone", "3", "0"] {
            assert_eq!(
                field(cohort(), typed),
                Err("Choose from the list, by number or by name.".into())
            );
        }
        let many = json!({ "type": "array", "items": cohort() });
        assert_eq!(field(many.clone(), "2"), Ok(json!(["replication"])));
        assert_eq!(
            field(many, "1, Replication"),
            Ok(json!(["discovery", "replication"]))
        );
    }

    #[test]
    fn another_extensions_values_are_checked_as_typed() {
        let samples = json!({ "type": "integer", "minimum": 1, "maximum": 10 });
        assert_eq!(field(samples.clone(), "4"), Ok(json!(4)));
        assert_eq!(
            field(samples.clone(), "four"),
            Err("Enter a whole number.".into())
        );
        assert_eq!(field(samples, "40"), Err("'it' must be at most 10.".into()));
        assert_eq!(
            field(json!({ "type": "number" }), "abc"),
            Err("Enter a number.".into())
        );
        assert_eq!(field(json!({ "type": "boolean" }), "y"), Ok(json!(true)));
        let name = json!({ "type": "string", "title": "Name", "minLength": 3 });
        assert_eq!(
            field(name, "ab"),
            Err("'Name' must be at least 3 characters long.".into())
        );
    }

    #[test]
    fn another_extensions_form_says_who_asks_and_reads_like_a_question() {
        let schema = json!({
            "type": "object",
            "properties": {
                "cohort": cohort(),
                "now": { "type": "boolean", "title": "Run now", "default": true },
                "reads": { "type": "integer", "title": "Reads", "minimum": 1 }
            },
            "required": ["cohort"]
        });
        let mut asking = Asking::new(&extension(schema));
        assert_eq!(asking.intro, "cohorts asks: Pick a run");
        let mut shown = Vec::new();
        while let Some(part) = asking.part() {
            let line = if part.starts_with("cohort") { "2" } else { "" };
            assert!(matches!(asking.reply(line), Reply::Took(_)));
            shown.push(part);
        }
        shown.sort();
        assert_eq!(
            shown,
            [
                "Reads, 1 or more",
                "Run now, yes or no, now Yes",
                "cohort, required\n1. Discovery\n2. Replication",
            ]
        );
        assert_eq!(
            asking.answer().unwrap(),
            json!({ "cohort": "replication", "now": true })
        );
        assert_eq!(asking.words(), "");
    }

    #[test]
    fn a_form_with_no_fields_is_a_yes_or_no() {
        for schema in [json!({}), json!({ "type": "object", "properties": {} })] {
            let mut asking = Asking::new(&extension(schema.clone()));
            assert_eq!(asking.part().unwrap(), "Go on, yes or no");
            assert!(matches!(asking.reply(""), Reply::Again(_)));
            assert_eq!(asking.reply("yes"), Reply::Took(None));
            assert_eq!(asking.answer(), Ok(json!({})));
            assert_eq!(Asking::new(&extension(schema)).reply("n"), Reply::Skipped);
        }
    }

    fn typed(request: &Request, lines: &[&str]) -> (Ended, String) {
        let mut lines = lines.iter();
        let mut out = Vec::new();
        let mut asking = Asking::new(request);
        let read = || Ok(lines.next().map(|line| line.to_string()));
        let ended = ask(&mut asking, read, &mut out).unwrap();
        let shown = String::from_utf8(out).unwrap();
        (ended, console::strip_ansi_codes(&shown).into_owned())
    }

    #[test]
    fn the_classic_prompt_prints_a_numbered_question_and_says_what_it_took() {
        let question = asks("Which patients next?", STAGES);
        let (ended, shown) = typed(&question, &["", "2"]);
        assert!(matches!(ended, Ended::Answered(_)));
        assert_eq!(
            shown,
            "\nWhich patients next?\n1. Stage II\n2. Stage III\n3. Both\n\
             Or write your own answer.\ns skips\n> Type an answer, or s to skip.\n> 2 → Stage III\n\n"
        );
        assert_eq!(typed(&question, &["s"]).0, Ended::Skipped);
        // Ctrl+C, or the end of the input.
        assert_eq!(typed(&question, &[]).0, Ended::Stopped);
    }

    /// An answer lands as the desktop's does: the values for the model, then the words, which only
    /// the person sees. One that comes too late changes nothing in the chat.
    #[tokio::test]
    async fn an_answer_is_recorded_shown_and_delivered_once() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SessionManager::new(tmp.path().to_path_buf());
        let kind = biorouter::session::session_manager::SessionType::User;
        let chat = store.create_session(tmp.path().into(), "Synthetic".into(), kind);
        let chat = chat.await.unwrap().id;
        let questions = ActionRequiredManager::global();
        for (answer, rows) in [(Some(json!({ "it": "discovery" })), 2), (None, 1)] {
            let schema = json!({ "type": "object", "properties": { "it": cohort() } });
            let waiting = questions.request_and_wait(
                "Pick a run".into(),
                schema,
                std::time::Duration::from_secs(30),
                Some(&chat),
            );
            let mut messages = Conversation::default();
            let answering = async {
                questions.request_arrived(&chat).await;
                let asked = questions.drain_requests(&chat);
                let id = Request::find(&asked[0]).unwrap().id;
                assert!(questions.is_waiting(&id));
                let sent = deliver(&store, &chat, &mut messages, &id, answer.clone()).await;
                assert_eq!(sent, Delivery::Delivered);
                id
            };
            let (got, id) = tokio::join!(waiting, answering);
            assert_eq!(got.unwrap(), answer);
            assert_eq!(messages.messages().len(), rows);
            assert!(!messages.messages()[0].is_user_visible());
            if rows == 2 {
                let shown = &messages.messages()[1];
                assert!(shown.is_user_visible() && !shown.is_agent_visible());
                assert!(shown.as_concat_text().contains("Discovery"), "{shown:?}");
            }
            assert!(!questions.is_waiting(&id));
            let late = deliver(&store, &chat, &mut messages, &id, answer).await;
            assert_eq!(late, Delivery::Late);
            assert_eq!(messages.messages().len(), rows);
        }
    }
}
