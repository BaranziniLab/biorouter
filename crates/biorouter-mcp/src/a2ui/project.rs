use super::{decode, express::compile, fold, summary, Refusal, MAX_BYTES};
use serde_json::Value;
use std::borrow::Cow;

pub(super) fn unavailable(reason: &str) -> String {
    format!("[A2UI display unavailable. {reason}]")
}

pub fn project_text(text: &str) -> String {
    let mut projector = TextProjector::default();
    let mut output = projector.push(text);
    output.push_str(&projector.finish());
    output
}

pub(super) fn express_body(source: &str) -> Option<&str> {
    let source = source.trim_matches(['\r', '\n']);
    let (first, rest) = source.split_once(['\r', '\n'])?;
    let (body, last) = rest.rsplit_once(['\r', '\n'])?;
    if Prefix::from_line(first).is_tag(false) && Prefix::from_line(last).is_tag(true) {
        Some(body)
    } else {
        None
    }
}

#[derive(Clone, Copy)]
struct Fence {
    marker: u8,
    width: usize,
}

#[derive(Clone, Copy)]
enum Delimiter {
    Express,
    Json(Fence),
}

const OPEN: &[u8] = b"<a2ui>";
const CLOSE: &[u8] = b"</a2ui>";
const LANGUAGE: &[u8] = b"a2ui";

// Classify each byte once even when a model emits a long fence or a long
// whitespace run one token at a time. Keep tracking ordinary Markdown fences
// after releasing their text so examples inside other code remain literal.
#[derive(Clone, Copy)]
enum Prefix {
    Indent(u8),
    Tag { closing: bool, matched: usize },
    Run(Fence),
    Info(Fence, usize),
    OtherCode(Fence),
    Prose,
}

impl Default for Prefix {
    fn default() -> Self {
        Self::Indent(0)
    }
}

impl Prefix {
    fn from_line(line: &str) -> Self {
        let mut prefix = Self::default();
        prefix.feed(line);
        prefix
    }

    fn feed(&mut self, line: &str) {
        for byte in line.bytes() {
            *self = match *self {
                Self::Indent(n) if byte == b' ' && n < 3 => Self::Indent(n + 1),
                Self::Indent(_) if byte == b'<' => Self::Tag {
                    closing: false,
                    matched: 1,
                },
                Self::Tag { matched: 1, .. } if byte == b'/' => Self::Tag {
                    closing: true,
                    matched: 2,
                },
                Self::Tag { closing, matched } => {
                    let tag = if closing { CLOSE } else { OPEN };
                    if tag.get(matched) == Some(&byte) {
                        Self::Tag {
                            closing,
                            matched: matched + 1,
                        }
                    } else if matched == tag.len() && matches!(byte, b' ' | b'\t') {
                        *self
                    } else {
                        Self::Prose
                    }
                }
                Self::Indent(_) if matches!(byte, b'`' | b'~') => Self::Run(Fence {
                    marker: byte,
                    width: 1,
                }),
                Self::Run(mut f) if f.marker == byte => {
                    f.width += 1;
                    Self::Run(f)
                }
                Self::Run(f) if f.width >= 3 => Self::info(f, 0, byte),
                Self::Info(f, matched) => Self::info(f, matched, byte),
                Self::OtherCode(f) if f.marker != b'`' || byte != b'`' => *self,
                Self::Prose => break,
                _ => Self::Prose,
            };
        }
    }

    fn info(fence: Fence, matched: usize, byte: u8) -> Self {
        if matches!(byte, b' ' | b'\t') && (matched == 0 || matched == LANGUAGE.len()) {
            Self::Info(fence, matched)
        } else if LANGUAGE.get(matched) == Some(&byte.to_ascii_lowercase()) {
            Self::Info(fence, matched + 1)
        } else if fence.marker == b'`' && byte == b'`' {
            Self::Prose
        } else {
            Self::OtherCode(fence)
        }
    }

    fn is_tag(self, ending: bool) -> bool {
        let len = if ending { CLOSE.len() } else { OPEN.len() };
        matches!(self, Self::Tag { closing, matched } if closing == ending && matched == len)
    }

    fn closes(self, delimiter: Delimiter) -> bool {
        match delimiter {
            Delimiter::Express => self.is_tag(true),
            Delimiter::Json(start) => matches!(self, Self::Run(f) | Self::Info(f, 0)
                if f.marker == start.marker && f.width >= start.width),
        }
    }

    fn opens(self) -> Option<Delimiter> {
        match self {
            Self::Info(f, n) if n == LANGUAGE.len() => Some(Delimiter::Json(f)),
            _ if self.is_tag(false) => Some(Delimiter::Express),
            _ => None,
        }
    }

    fn code_fence(self) -> Option<Fence> {
        match self {
            Self::Run(f) | Self::Info(f, _) | Self::OtherCode(f) if f.width >= 3 => Some(f),
            _ => None,
        }
    }
}

struct Block {
    delimiter: Delimiter,
    source: super::Checked<String>,
    nested: usize,
}

impl Block {
    fn closes(&mut self, prefix: Prefix) -> bool {
        // An inner close must never return the rest of a malformed block to
        // the prose stream, even after we stop retaining its source.
        if matches!(self.delimiter, Delimiter::Express) && prefix.is_tag(false) {
            self.source = Err("Nested A2UI Express blocks are unsupported.");
            self.nested += 1;
        } else if prefix.closes(self.delimiter) {
            if self.nested == 0 {
                return true;
            }
            self.nested -= 1;
        }
        false
    }
}

/// Streaming projection for one assistant message. Only possible delimiters
/// and a single incomplete protocol block need buffering.
#[derive(Default)]
pub struct TextProjector {
    code: Option<Fence>,
    block: Option<Block>,
    prefix: Prefix,
    pending: String,
    captured: Option<Vec<Vec<Value>>>,
}

impl TextProjector {
    /// Only callers with a negotiated structured channel need to retain groups.
    pub fn with_messages() -> Self {
        Self {
            captured: Some(Vec::new()),
            ..Self::default()
        }
    }

    pub fn take_messages(&mut self) -> Vec<Vec<Value>> {
        self.captured
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    pub fn push(&mut self, delta: &str) -> String {
        let mut output = String::new();
        for part in delta.split_inclusive(['\r', '\n']) {
            let line = part.trim_end_matches(['\r', '\n']);
            self.prefix.feed(line);
            if let Some(block) = &mut self.block {
                if self.pending.len() + part.len() > MAX_BYTES {
                    block.source = Err("A2UI content exceeds 1 MiB.");
                } else if block.source.is_ok() {
                    self.pending.push_str(part);
                }
            } else if self.code.is_some()
                || matches!(
                    self.prefix,
                    Prefix::Prose | Prefix::OtherCode(_) | Prefix::Tag { closing: true, .. }
                )
            {
                output.push_str(&self.pending);
                self.pending.clear();
                output.push_str(part);
            } else {
                self.pending.push_str(part);
            }
            if line.len() != part.len() {
                self.finish_line(&mut output, part.chars().next_back());
            }
        }
        output
    }

    pub fn finish(&mut self) -> String {
        let mut output = String::new();
        self.finish_line(&mut output, None);
        if self.block.take().is_some() {
            output.push_str(&unavailable(
                "The answer ended before the closing delimiter.",
            ));
        }
        self.code = None;
        output
    }

    fn finish_line(&mut self, output: &mut String, ending: Option<char>) {
        let prefix = std::mem::take(&mut self.prefix);
        if let Some(block) = &mut self.block {
            if block.closes(prefix) {
                let block = self.block.take().expect("active A2UI block");
                let text = self.complete(block).unwrap_or_else(|e| unavailable(&e));
                output.push_str(&text);
                if let Some(end) = ending {
                    output.push(end);
                }
            } else if let Ok(source) = &mut block.source {
                if source.len() + self.pending.len() > MAX_BYTES {
                    block.source = Err("A2UI content exceeds 1 MiB.");
                } else {
                    source.push_str(&self.pending);
                }
            }
        } else if let Some(code) = self.code {
            if prefix.closes(Delimiter::Json(code)) {
                self.code = None;
            }
        } else if let Some(delimiter) = prefix.opens() {
            self.block = Some(Block {
                delimiter,
                source: Ok(String::new()),
                nested: 0,
            });
        } else {
            self.code = prefix.code_fence();
            output.push_str(&self.pending);
        }
        self.pending.clear();
    }

    fn complete(&mut self, block: Block) -> Result<String, Refusal> {
        let source = block.source?;
        let messages = match block.delimiter {
            Delimiter::Json(_) => decode(&source)?,
            Delimiter::Express => compile(&source).map_err(|reason| match reason {
                Cow::Owned(_) => reason,
                Cow::Borrowed(_) => "Invalid or unsupported A2UI Express content.".into(),
            })?,
        };
        let summary = super::in_prose(&messages, summary::render(&fold(&messages)?));
        if let Some(captured) = &mut self.captured {
            captured.push(messages);
        }
        Ok(summary)
    }
}
