use super::Intent;

#[cfg(test)]
mod tests {
    use super::Intent;

    #[test]
    fn parses_only_complete_direct_requests() {
        for text in ["please CONNECT to Crew Lab-1", "launch Crew Lab-1"] {
            assert!(
                Intent::parse(text)
                    == Some(Intent::Connect {
                        connection: "Lab-1".into(),
                    })
            );
        }
        assert!(
            Intent::parse("send “  Ready!  ” to #Team on CREW Lab")
                == Some(Intent::Send {
                    connection: "Lab".into(),
                    channel: "Team".into(),
                    text: "  Ready!  ".into(),
                })
        );
        for (suffix, enable) in [("", false), (" AND enable", true)] {
            let text = format!("INSTALL baam extension Fixture-1{suffix}");
            assert!(
                Intent::parse(&text)
                    == Some(Intent::Install {
                        registry_id: "Fixture-1".into(),
                        enable,
                    })
            );
        }
    }

    #[test]
    fn rejects_incidental_or_ambiguous_requests() {
        for text in [
            "launch Crew",
            "launch the app",
            "launch Crew Lab if needed",
            "don't connect to Crew Lab",
            "They told me to connect to Crew Lab",
            "“connect to Crew Lab”",
            "connect to Crew Lab and send a message",
            "connect to Crew https://crew.example",
            "connect to Crew Lab\n",
            "send ready to #general on Crew Lab",
            "send “ready” to #general on Crew Lab if connected",
            "send “ready” to #general on Crew Lab and attach the file",
            "send “ready\nset” to #general on Crew Lab",
            "send “ready\" to #general on Crew Lab",
            "send “” to #general on Crew Lab",
            "install BAAM extension Fixture;open",
            "install BAAM extension Fixture and enable it",
            "install BAAM extension Fixture and delete the old one",
            "install BAAM extension https://example.com/fixture",
        ] {
            assert!(Intent::parse(text).is_none(), "{text:?}");
        }
    }
}

impl Intent {
    pub fn parse(text: &str) -> Option<Self> {
        if text.chars().any(char::is_control) {
            return None;
        }
        let text = text.trim_matches(' ');
        let text = after_word(text, "please").unwrap_or(text);

        if let Some(target) = after_word(text, "connect")
            .and_then(|text| after_word(text, "to"))
            .or_else(|| after_word(text, "launch"))
        {
            return Some(Self::Connect {
                connection: crew_connection(target)?,
            });
        }

        if let Some(message) = after_word(text, "send") {
            let closing = match message.chars().next()? {
                '“' => '”',
                '‘' => '’',
                '"' => '"',
                '\'' => '\'',
                _ => return None,
            };
            let opening = message.chars().next()?;
            let (body, target) = message[opening.len_utf8()..].split_once(closing)?;
            if body.trim().is_empty() {
                return None;
            }
            let target = after_word(target.strip_prefix(' ')?.trim_start_matches(' '), "to")?;
            let (channel, target) = target.strip_prefix('#')?.split_once(' ')?;
            let target = after_word(target.trim_start_matches(' '), "on")?;
            return Some(Self::Send {
                connection: crew_connection(target)?,
                channel: identifier(channel)?.to_owned(),
                text: body.to_owned(),
            });
        }

        let package = after_word(
            after_word(after_word(text, "install")?, "BAAM")?,
            "extension",
        )?;
        let (registry_id, enable) = match package.split_once(' ') {
            Some((id, suffix))
                if after_word(suffix.trim_start_matches(' '), "and")
                    .is_some_and(|suffix| suffix.eq_ignore_ascii_case("enable")) =>
            {
                (id, true)
            }
            Some(_) => return None,
            None => (package, false),
        };
        Some(Self::Install {
            registry_id: identifier(registry_id)?.to_owned(),
            enable,
        })
    }
}

fn after_word<'a>(text: &'a str, expected: &str) -> Option<&'a str> {
    let (word, rest) = text.split_once(' ')?;
    word.eq_ignore_ascii_case(expected)
        .then(|| rest.trim_start_matches(' '))
}

fn crew_connection(text: &str) -> Option<String> {
    Some(identifier(after_word(text, "Crew")?)?.to_owned())
}

fn identifier(text: &str) -> Option<&str> {
    let mut bytes = text.bytes();
    (bytes.next()?.is_ascii_alphanumeric()
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
    .then_some(text)
}
