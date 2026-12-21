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
    fn parses_explicit_requests_with_shorter_phrasing() {
        for text in ["launch Crew", "please connect to Crew."] {
            assert!(
                Intent::parse(text)
                    == Some(Intent::Connect {
                        connection: String::new()
                    })
            );
        }
        assert!(
            Intent::parse("send “ready.” to #general on Crew.")
                == Some(Intent::Send {
                    connection: String::new(),
                    channel: "general".into(),
                    text: "ready.".into(),
                })
        );
        for text in [
            "install Fixture-1 from BAAM",
            "please install the extension Fixture-1 from BAAM.",
            "install extension Fixture-1 from BAAM",
            "install the BAAM extension Fixture-1",
            "install BAAM extension Fixture-1 from BAAM",
        ] {
            assert!(
                Intent::parse(text)
                    == Some(Intent::Install {
                        registry_id: "Fixture-1".into(),
                        enable: false,
                    }),
                "{text:?}"
            );
        }
    }

    #[test]
    fn rejects_incidental_or_ambiguous_requests() {
        for text in [
            "launch the app",
            "launch Crew..",
            "connect to Crew and then launch it",
            "send “ready” to #general on Crew and attach the file",
            "install Fixture",
            "install extension Fixture",
            "install the extension Fixture",
            "install Fixture from another registry",
            "install Fixture from BAAM and delete the old one",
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
        let text = text.strip_suffix('.').unwrap_or(text);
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

        let package = after_word(text, "install")?;
        if let Some((id, suffix)) = package.split_once(' ') {
            if from_baam(suffix) {
                return Some(Self::Install {
                    registry_id: identifier(id)?.to_owned(),
                    enable: false,
                });
            }
        }

        let article = after_word(package, "the");
        let package = article.unwrap_or(package);
        let baam_prefix = after_word(package, "BAAM");
        let package = baam_prefix.unwrap_or(package);
        let package = after_word(package, "extension")?;

        let (registry_id, enable) = match package.split_once(' ') {
            Some((id, suffix)) if from_baam(suffix) => (id, false),
            Some((id, suffix))
                if baam_prefix.is_some()
                    && after_word(suffix.trim_start_matches(' '), "and")
                        .is_some_and(|suffix| suffix.eq_ignore_ascii_case("enable")) =>
            {
                (id, true)
            }
            None if baam_prefix.is_some() => (package, false),
            _ => return None,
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

fn from_baam(text: &str) -> bool {
    after_word(text.trim_start_matches(' '), "from")
        .is_some_and(|source| source.eq_ignore_ascii_case("BAAM"))
}

fn crew_connection(text: &str) -> Option<String> {
    if text.eq_ignore_ascii_case("Crew") {
        return Some(String::new());
    }
    Some(identifier(after_word(text, "Crew")?)?.to_owned())
}

fn identifier(text: &str) -> Option<&str> {
    let mut bytes = text.bytes();
    (bytes.next()?.is_ascii_alphanumeric()
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
    .then_some(text)
}
