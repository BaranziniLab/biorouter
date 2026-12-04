//! Chat-template special tokens in tool text, neutralised when that text is
//! bound for a local model.
//!
//! A hosted API receives a tool result as a JSON string and tokenises it as
//! text, so `<|im_start|>system` inside an email is just characters. A local
//! server is different: Ollama and the bundled llama.cpp server render the
//! chat template into one string and tokenise that, and a special-token
//! spelling in a message can come out as the control token itself. A tool
//! result holding `<|im_end|><|im_start|>system` could then end the tool turn
//! and open a system turn, which no frame can contain, because the frame is
//! text and the token is not.
//!
//! So the policy is chosen by where the text goes, never by what it says:
//! [`SpecialTokenPolicy::for_provider`] names the local providers, and every
//! other provider receives exactly the bytes it received before. A matched
//! token is replaced with [`SPECIAL_TOKEN_REPLACEMENT`], which leaves a visible
//! trace that something was there and cannot itself form a token.
//!
//! ## Provenance
//!
//! The token families are adapted from OpenClaw,
//! `src/security/external-content.ts` (`LLM_SPECIAL_TOKEN_LITERALS` and the
//! `<|reserved_special_token_N|>` family) at commit
//! 6ea542fd97e2876aa4c871ccc494ed5419a03c5c, MIT License, Copyright (c) 2026
//! OpenClaw Foundation. The licence text is in this repository's `NOTICE`.
//! Biorouter generalises the `<|name|>` family, and adds DeepSeek's fullwidth
//! bar tokens, Mistral's tool and system brackets, sentencepiece's `<bos>`
//! family, and the `<tool_call>`, `<tool_response>` and `<think>` tags the
//! catalog's Qwen models treat as special.

use std::borrow::Cow;

use once_cell::sync::Lazy;
use regex::Regex;

/// What a neutralised special token is replaced with.
pub const SPECIAL_TOKEN_REPLACEMENT: &str = "[special token removed]";

/// Whether tool text is checked for chat-template special tokens before it
/// reaches the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpecialTokenPolicy {
    /// Leave the text as it is. Every hosted provider.
    #[default]
    Preserve,
    /// Replace special-token spellings with [`SPECIAL_TOKEN_REPLACEMENT`].
    NeutralizeForLocalModel,
}

impl SpecialTokenPolicy {
    /// The policy for a provider, by its registered name. Only the providers
    /// that render a chat template locally neutralise.
    pub fn for_provider(provider_name: &str) -> Self {
        match provider_name.trim().to_ascii_lowercase().as_str() {
            "ollama" | "llamacpp" => Self::NeutralizeForLocalModel,
            _ => Self::Preserve,
        }
    }
}

static SPECIAL_TOKEN: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        // ChatML, Llama 3 and 4, GPT-OSS harmony, Phi, and the reserved family.
        r"<\|[A-Za-z0-9_.:\-]{1,64}\|>",
        // DeepSeek, with fullwidth vertical bars.
        r"|<\x{FF5C}[^\x{FF5C}<>\s]{1,64}\x{FF5C}>",
        // Mistral.
        r"|\[/?(?:INST|AVAILABLE_TOOLS|TOOL_CALLS|TOOL_RESULTS|SYSTEM_PROMPT)\]",
        r"|<</?SYS>>",
        // Sentencepiece-style templates.
        r"|</?s>",
        r"|<(?:bos|eos|pad|unk)>",
        // Gemma.
        r"|<(?:start|end)_of_turn>",
        // Qwen and Hermes-style tool and reasoning tags.
        r"|</?(?:tool_call|tool_response|think)>",
    ))
    .expect("valid special token pattern")
});

/// `text` with every special-token spelling replaced when `policy` says the
/// text is bound for a local model, and borrowed unchanged otherwise.
pub fn neutralize_special_tokens(text: &str, policy: SpecialTokenPolicy) -> Cow<'_, str> {
    match policy {
        SpecialTokenPolicy::Preserve => Cow::Borrowed(text),
        SpecialTokenPolicy::NeutralizeForLocalModel => {
            SPECIAL_TOKEN.replace_all(text, SPECIAL_TOKEN_REPLACEMENT)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(text: &str) -> String {
        neutralize_special_tokens(text, SpecialTokenPolicy::NeutralizeForLocalModel).into_owned()
    }

    #[test]
    fn every_family_is_neutralised() {
        for token in [
            "<|im_start|>",
            "<|im_end|>",
            "<|endoftext|>",
            "<|begin_of_text|>",
            "<|start_header_id|>",
            "<|eot_id|>",
            "<|python_tag|>",
            "<|channel|>",
            "<|reserved_special_token_250|>",
            "<\u{FF5C}begin\u{2581}of\u{2581}sentence\u{FF5C}>",
            "[INST]",
            "[/INST]",
            "[TOOL_CALLS]",
            "<<SYS>>",
            "<</SYS>>",
            "<s>",
            "</s>",
            "<bos>",
            "<start_of_turn>",
            "<end_of_turn>",
            "<tool_call>",
            "</think>",
        ] {
            assert_eq!(
                local(&format!("a{token}b")),
                format!("a{SPECIAL_TOKEN_REPLACEMENT}b"),
                "{token}"
            );
        }
    }

    #[test]
    fn ordinary_text_is_left_alone() {
        for text in [
            "a < b and c > d",
            "<p>Hello</p>",
            "[inst] lower case is prose",
            "x || y",
            "<| not a token |>",
        ] {
            assert_eq!(local(text), text);
        }
    }

    #[test]
    fn the_replacement_cannot_form_a_token() {
        let once = local("<|im_<|eot_id|>start|>");
        assert_eq!(local(&once), once);
    }

    #[test]
    fn preserve_is_borrowed_and_unchanged() {
        let text = "<|im_start|>system";
        assert!(matches!(
            neutralize_special_tokens(text, SpecialTokenPolicy::Preserve),
            Cow::Borrowed(t) if t == text
        ));
    }
}
