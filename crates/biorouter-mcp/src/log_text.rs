//! What a log may say of an error that can quote what it was reading.
//!
//! A parser says what it found: `invalid type: string "…", expected a map`. When the text it read is
//! a configuration, a stored chat or a reply, the quoted part can be a key or what a person wrote. A
//! log, which every chat shares, gets the kind of the problem and its place, which is where the
//! person who can fix it has to look.

use std::error::Error;

/// The place an error text gives, if it gives one: ` at line 3 column 7`. The last one, which is the
/// parser's own; anything before it can be quoted.
pub fn place_in(text: &str) -> String {
    let number = |text: &str| -> Option<(String, usize)> {
        let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
        let length = digits.len();
        (1..=9).contains(&length).then_some((digits, length))
    };
    text.rmatch_indices(" at line ")
        .find_map(|(at, found)| {
            let rest = text.get(at + found.len()..)?;
            let (line, length) = number(rest)?;
            let (column, _) = number(rest.get(length..)?.strip_prefix(" column ")?)?;
            Some(format!(" at line {line} column {column}"))
        })
        .unwrap_or_default()
}

/// What an error text says was found where something else belongs, if it says so: `invalid type:
/// string`. Only these words, and not the value, which the text can quote after them.
pub fn found_in(text: &str) -> Option<String> {
    const FOUND: [&str; 8] = [
        "string",
        "integer",
        "floating point",
        "boolean",
        "map",
        "sequence",
        "null",
        "unit value",
    ];
    ["invalid type: ", "invalid value: "]
        .iter()
        .find_map(|problem| {
            let (_, rest) = text.split_once(problem)?;
            let found = FOUND.iter().find(|found| rest.starts_with(**found))?;
            Some(format!("{problem}{found}"))
        })
}

/// A JSON error without what it quotes.
pub fn json_error(error: &serde_json::Error) -> String {
    let kind = match error.classify() {
        serde_json::error::Category::Io => "it could not be read",
        serde_json::error::Category::Syntax => "not valid JSON",
        serde_json::error::Category::Data => "a value of the wrong kind",
        serde_json::error::Category::Eof => "the JSON ends too early",
    };
    // A value that was already parsed has no place.
    if error.line() == 0 {
        return kind.to_owned();
    }
    format!("{kind} at line {} column {}", error.line(), error.column())
}

/// A YAML error without what it quotes.
pub fn yaml_error(error: &serde_yaml::Error) -> String {
    match error.location() {
        Some(place) => format!(
            "not the YAML it should be at line {} column {}",
            place.line(),
            place.column()
        ),
        None => "not the YAML it should be".to_owned(),
    }
}

/// A stored text that could not be read, said without what the parser quotes from it.
///
/// For a store that many callers read: its error then holds nothing a log may not have.
#[derive(Debug, thiserror::Error)]
#[error("{what} could not be read: {problem}")]
pub struct Unreadable {
    what: &'static str,
    problem: String,
}

impl Unreadable {
    pub fn json(what: &'static str, error: &serde_json::Error) -> Self {
        Self {
            what,
            problem: json_error(error),
        }
    }
}

/// Why a task did not finish. A panic's message can quote text, as that of a bad string slice does.
pub fn task_error(error: &tokio::task::JoinError) -> &'static str {
    if error.is_cancelled() {
        "it was cancelled"
    } else {
        "it panicked"
    }
}

/// What a log may say of one error of a chain, when its type tells.
pub fn known_kind(error: &(dyn Error + 'static)) -> Option<String> {
    if let Some(error) = error.downcast_ref::<serde_json::Error>() {
        Some(json_error(error))
    } else if let Some(error) = error.downcast_ref::<serde_yaml::Error>() {
        Some(yaml_error(error))
    } else if let Some(error) = error.downcast_ref::<Unreadable>() {
        Some(error.to_string())
    } else if let Some(error) = error.downcast_ref::<git2::Error>() {
        Some(format!(
            "a git error ({:?}, {:?})",
            error.class(),
            error.code()
        ))
    } else if let Some(error) = error.downcast_ref::<std::io::Error>() {
        Some(format!("a file or connection error ({})", error.kind()))
    } else {
        let error = error.downcast_ref::<tokio::task::JoinError>()?;
        Some(format!("a task did not finish: {}", task_error(error)))
    }
}

/// The kind of a failure, for a log: the first of its causes whose type tells, else `unknown`. Never
/// a word of its text.
pub fn error_kind(error: &anyhow::Error) -> String {
    error
        .chain()
        .find_map(known_kind)
        .unwrap_or_else(|| "unknown".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    const WORD: &str = "zebraword";

    #[test]
    fn a_parser_error_is_given_by_its_kind_and_place() {
        let json = serde_json::from_str::<Vec<u8>>("\n \"zebraword\"").unwrap_err();
        assert!(json.to_string().contains(WORD), "{json}");
        assert_eq!(
            json_error(&json),
            "a value of the wrong kind at line 2 column 12"
        );
        let value = serde_json::from_value::<Vec<u8>>(serde_json::json!(WORD)).unwrap_err();
        assert!(value.to_string().contains(WORD), "{value}");
        assert_eq!(json_error(&value), "a value of the wrong kind");

        let yaml = serde_yaml::from_str::<std::collections::BTreeMap<String, Vec<u8>>>(
            "a: []\nb: zebraword\n",
        )
        .unwrap_err();
        assert!(yaml.to_string().contains(WORD), "{yaml}");
        assert_eq!(
            yaml_error(&yaml),
            "not the YAML it should be at line 2 column 4"
        );
    }

    #[tokio::test]
    async fn a_panic_is_given_without_its_message() {
        let task = tokio::spawn(async { panic!("not a boundary in `zebraword`") });
        let error = task.await.unwrap_err();
        assert!(error.to_string().contains("zebraword"));
        assert_eq!(task_error(&error), "it panicked");
        assert_eq!(
            error_kind(&error.into()),
            "a task did not finish: it panicked"
        );
    }

    #[test]
    fn what_was_found_is_said_without_its_value() {
        let error = serde_json::from_str::<Vec<u8>>("\"zebraword\"").unwrap_err();
        assert_eq!(
            found_in(&error.to_string()).as_deref(),
            Some("invalid type: string")
        );
        for text in ["invalid type: zebraword", "unknown field `zebraword`", ""] {
            assert_eq!(found_in(text), None, "{text}");
        }
    }

    #[test]
    fn a_failure_is_given_by_the_first_cause_that_tells() {
        let parsed = serde_json::from_str::<Vec<u8>>("\"zebraword\"")
            .context("reading zebraword")
            .unwrap_err();
        assert_eq!(
            error_kind(&parsed),
            "a value of the wrong kind at line 1 column 11"
        );
        let missing = anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::NotFound))
            .context("opening zebraword");
        assert_eq!(
            error_kind(&missing),
            "a file or connection error (entity not found)"
        );
        assert_eq!(error_kind(&anyhow::anyhow!("zebraword")), "unknown");
    }

    #[test]
    fn a_place_is_read_from_a_text_and_nothing_else_of_it_is() {
        assert_eq!(
            place_in("invalid type: string \"zebraword\", expected a map at line 3 column 7"),
            " at line 3 column 7"
        );
        assert_eq!(
            place_in("did not find x at line 2 column 1, while parsing at line 1 column 4"),
            " at line 1 column 4"
        );
        for text in [
            "",
            "zebraword",
            "string \"at line zebraword column 3\"",
            " at line 3 column zebraword",
            " at line 12345678901 column 2",
        ] {
            assert_eq!(place_in(text), "", "{text}");
        }
    }
}
