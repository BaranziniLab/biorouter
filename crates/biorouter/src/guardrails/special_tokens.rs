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
//! [`SpecialTokenPolicy::for_bound_provider`] asks the provider instance a chat
//! is bound to where it resolved, and every provider it does not judge local
//! receives exactly the bytes it received before. A matched token is replaced
//! with [`SPECIAL_TOKEN_REPLACEMENT`], which leaves a visible trace that
//! something was there and cannot itself form a token.
//!
//! ⚠ Nothing in the agent loop calls it yet. `Agent::integrate_tool_result`
//! still runs the guard with no special-token step, so neutralisation is off
//! for the parent model until the integration patch described in
//! `docs/security/connector-tool-output.md` derives the policy there.
//!
//! ## Provenance
//!
//! The token families are adapted from OpenClaw,
//! `src/security/external-content.ts` (`LLM_SPECIAL_TOKEN_LITERALS` and the
//! `<|reserved_special_token_N|>` family) at commit
//! 6ea542fd97e2876aa4c871ccc494ed5419a03c5c, MIT License, Copyright (c) 2026
//! OpenClaw Foundation. The licence text is in this repository's `NOTICE`.
//! Biorouter generalises the `<|name|>` family, and adds Gemma 4's one-bar
//! tokens (`<|turn>`, `<turn|>`) and `<|"|>`, DeepSeek's fullwidth bar tokens,
//! Mistral's tool, system and reasoning brackets, GLM's `[gMASK]` and `<sop>`,
//! sentencepiece's `<bos>` family with Gemma's `<mask>` and `<unusedN>`, and
//! the `<tool_call>`, `<tool_response>` and `<think>` tags the catalog's Qwen
//! models treat as special. Placeholders a template uses for images and
//! fill-in-the-middle, and a bare `[MASK]`, which is ordinary prose about
//! masked language models, are left alone.

use std::borrow::Cow;
use std::sync::Arc;

use once_cell::sync::Lazy;
use regex::Regex;

use crate::privacy::affiliation::runs_on_this_computer;
use crate::providers::base::Provider;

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
    /// The policy for the provider **instance** a chat is bound to.
    ///
    /// It neutralises when the language model may render its chat template
    /// itself, and leaves the bytes alone for every other provider. Read off
    /// the instance, as the privacy gates read tier and affiliation, because a
    /// name proves nothing: a custom provider on the Ollama engine is named by
    /// the person who added it. Each layer, from the one passed in down through
    /// the decision-bound wrapper's language model, neutralises when any of
    /// these holds:
    ///
    /// 1. it is a lead/worker composite, which names no inner provider and may
    ///    switch sides between turns, so it fails closed;
    /// 2. its affiliation says it runs on this computer (the sidecar, or an
    ///    Ollama or llama.cpp server on a loopback host);
    /// 3. the destination it reports is a loopback origin (a local
    ///    OpenAI-compatible server under any name);
    /// 4. its registered name, before a profile's `@alias`, is `ollama` or
    ///    `llamacpp`, whose servers render the template wherever they run.
    ///
    /// A chain of wrappers deeper than [`MAX_UNWRAPPED_LAYERS`] fails closed.
    /// Neutralising text for a hosted model costs a few replaced spellings;
    /// preserving it for a local one can hand a stranger a control token.
    pub fn for_bound_provider(provider: &dyn Provider) -> Self {
        if may_render_its_own_template(provider) {
            Self::NeutralizeForLocalModel
        } else {
            Self::Preserve
        }
    }
}

/// How many layers [`SpecialTokenPolicy::for_bound_provider`] reads before it
/// stops and neutralises. The agent installs one decision-bound wrapper at
/// most; the bound guards against a provider whose wrapped model never ends.
const MAX_UNWRAPPED_LAYERS: usize = 8;

/// Whether any layer of `provider` may render a chat template itself.
fn may_render_its_own_template(provider: &dyn Provider) -> bool {
    let mut unwrapped: Option<Arc<dyn Provider>> = None;
    for _ in 0..MAX_UNWRAPPED_LAYERS {
        let layer: &dyn Provider = unwrapped.as_deref().unwrap_or(provider);
        if layer_may_render_its_own_template(layer) {
            return true;
        }
        match layer.decision_bound_inner() {
            Some(inner) => unwrapped = Some(inner),
            None => return false,
        }
    }
    true
}

/// One layer's own answer, without unwrapping. Each rung is described on
/// [`SpecialTokenPolicy::for_bound_provider`].
fn layer_may_render_its_own_template(layer: &dyn Provider) -> bool {
    if layer.as_lead_worker().is_some() {
        return true;
    }
    let affiliation = layer.affiliation();
    if runs_on_this_computer(affiliation.as_ref()) {
        return true;
    }
    if layer
        .computer_use_destination()
        .as_deref()
        .is_some_and(crate::providers::is_loopback_host)
    {
        return true;
    }
    names_a_template_rendering_engine(layer.get_name())
}

/// `ollama` or `llamacpp`, before a profile selector's `@alias`, in any case.
fn names_a_template_rendering_engine(name: &str) -> bool {
    let registered = name.split('@').next().unwrap_or(name);
    matches!(
        registered.trim().to_ascii_lowercase().as_str(),
        "ollama" | "llamacpp"
    )
}

static SPECIAL_TOKEN: Lazy<Regex> =
    Lazy::new(|| Regex::new(SPECIAL_TOKEN_PATTERN).expect("valid special token pattern"));

/// Every special-token spelling the neutraliser replaces.
const SPECIAL_TOKEN_PATTERN: &str = concat!(
    // ChatML, Llama 3 and 4, GPT-OSS harmony, Phi, GLM, the reserved family,
    // and Gemma 4's `<|think|>` and its `<|"|>` string delimiter.
    r"<\|[^\s<>|]{1,64}\|>",
    // Gemma 4's one-bar tokens: `<|turn>` opens, `<turn|>` closes.
    r"|<\|[A-Za-z][A-Za-z0-9_.:\-]{0,63}>",
    r"|<[A-Za-z][A-Za-z0-9_.:\-]{0,63}\|>",
    // DeepSeek, with fullwidth vertical bars.
    r"|<\x{FF5C}[^\x{FF5C}<>\s]{1,64}\x{FF5C}>",
    // Mistral and Magistral.
    r"|\[/?(?:INST|AVAILABLE_TOOLS|TOOL_CALLS|TOOL_RESULTS|TOOL_CONTENT|SYSTEM_PROMPT|THINK|ARGS|CALL_ID)\]",
    r"|<</?SYS>>",
    // GLM.
    r"|\[[gs]MASK\]|<[se]op>",
    // Sentencepiece-style templates, Gemma's mask and unused tokens.
    r"|</?s>",
    r"|<(?:bos|eos|pad|unk|mask)>",
    r"|<unused[0-9]{1,4}>",
    // Gemma.
    r"|<(?:start|end)_of_(?:turn|image)>",
    // Qwen and Hermes-style tool and reasoning tags.
    r"|</?(?:tool_call|tool_response|think)>",
);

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

    /// Gemma 4 writes its turn, tool and channel tokens with one bar
    /// (`<|turn>` opens, `<turn|>` closes) and quotes with `<|"|>`; Gemma,
    /// GLM and newer Mistral templates add spellings of their own.
    #[test]
    fn the_one_bar_and_newer_families_are_neutralised() {
        for token in [
            "<|\"|>",
            "<|turn>",
            "<turn|>",
            "<|think|>",
            "<|tool>",
            "<tool|>",
            "<|tool_call>",
            "<tool_call|>",
            "<|tool_response>",
            "<tool_response|>",
            "<|channel>",
            "<channel|>",
            "<|image>",
            "<image|>",
            "<|audio|>",
            "<mask>",
            "<unused0>",
            "<unused98>",
            "<start_of_image>",
            "<end_of_image>",
            "[gMASK]",
            "[sMASK]",
            "<sop>",
            "<eop>",
            "[TOOL_CONTENT]",
            "[THINK]",
            "[/THINK]",
            "[ARGS]",
            "[CALL_ID]",
            "[/TOOL_RESULTS]",
            "[/SYSTEM_PROMPT]",
            "[/AVAILABLE_TOOLS]",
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
            "f <$> x <|> g",
            "f <| x |> g",
            "a [MASK] b, as in a masked language model",
            "<mark>marked</mark> <unused>",
            "[img]picture[/img]",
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

    /// The policy is read off the provider instance the chat is bound to, as
    /// the privacy gates read it, never off a name alone.
    mod bound_provider {
        use std::sync::Arc;

        use async_trait::async_trait;
        use rmcp::model::Tool;

        use super::super::SpecialTokenPolicy;
        use crate::conversation::message::Message;
        use crate::model::ModelConfig;
        use crate::privacy::affiliation::ModelAffiliation;
        use crate::providers::base::{
            LeadWorkerProviderTrait, Provider, ProviderMetadata, ProviderUsage,
        };
        use crate::providers::errors::ProviderError;

        const NEUTRALIZE: SpecialTokenPolicy = SpecialTokenPolicy::NeutralizeForLocalModel;
        const PRESERVE: SpecialTokenPolicy = SpecialTokenPolicy::Preserve;

        /// A provider that reports what the test sets and nothing else.
        /// `local` stands for an instance that resolved to this machine,
        /// `inner` for the decision-bound wrapper's language model, and `pair`
        /// for a lead/worker composite.
        #[derive(Default)]
        struct Bound {
            name: &'static str,
            local: bool,
            destination: Option<&'static str>,
            inner: Option<Arc<dyn Provider>>,
            pair: bool,
        }

        impl Bound {
            fn hosted(name: &'static str, destination: &'static str) -> Self {
                Self {
                    name,
                    destination: Some(destination),
                    ..Self::default()
                }
            }

            fn wrapping(inner: Arc<dyn Provider>) -> Self {
                Self {
                    inner: Some(inner),
                    ..Self::hosted("versa_azure", "https://gateway.example.org")
                }
            }
        }

        impl LeadWorkerProviderTrait for Bound {
            fn get_model_info(&self) -> (String, String) {
                (String::new(), String::new())
            }
            fn get_active_model(&self) -> String {
                String::new()
            }
            fn get_settings(&self) -> (usize, usize, usize) {
                (0, 0, 0)
            }
            fn get_config_generation(&self) -> &str {
                ""
            }
        }

        #[async_trait]
        impl Provider for Bound {
            fn metadata() -> ProviderMetadata {
                ProviderMetadata::empty()
            }
            fn get_name(&self) -> &str {
                self.name
            }
            fn computer_use_destination(&self) -> Option<String> {
                self.destination.map(str::to_string)
            }
            fn affiliation(&self) -> Option<ModelAffiliation> {
                self.local.then_some(ModelAffiliation::Local)
            }
            fn decision_bound_inner(&self) -> Option<Arc<dyn Provider>> {
                self.inner.clone()
            }
            fn as_lead_worker(&self) -> Option<&dyn LeadWorkerProviderTrait> {
                if self.pair {
                    Some(self)
                } else {
                    None
                }
            }
            fn get_model_config(&self) -> ModelConfig {
                ModelConfig::new_or_fail("test-model")
            }
            async fn complete_with_model(
                &self,
                _model_config: &ModelConfig,
                _system: &str,
                _messages: &[Message],
                _tools: &[Tool],
            ) -> Result<(Message, ProviderUsage), ProviderError> {
                unreachable!("this fixture exists only to be asked where it runs")
            }
        }

        fn policy(provider: Bound) -> SpecialTokenPolicy {
            SpecialTokenPolicy::for_bound_provider(&provider)
        }

        #[test]
        fn a_hosted_provider_receives_the_same_bytes() {
            for (name, destination) in [
                ("anthropic", "https://api.anthropic.com"),
                ("openai", "https://api.openai.com"),
                ("versa_azure", "https://gateway.example.org"),
                ("claude_code", "https://api.anthropic.com"),
                ("codex", "https://api.openai.com"),
                ("custom_vllm", "https://localhost.example.org"),
            ] {
                assert_eq!(policy(Bound::hosted(name, destination)), PRESERVE, "{name}");
            }
            assert_eq!(
                policy(Bound::default()),
                PRESERVE,
                "a provider that says nothing"
            );
        }

        /// A custom provider on the Ollama engine is named by the person, so
        /// its name proves nothing: the instance says where it resolved.
        #[test]
        fn a_provider_that_runs_here_neutralises_whatever_its_name() {
            let custom_engine = Bound {
                name: "lab_ollama",
                local: true,
                ..Bound::default()
            };
            assert_eq!(policy(custom_engine), NEUTRALIZE);
            for destination in [
                "http://127.0.0.1:1234",
                "http://localhost:8080/v1",
                "http://[::1]:11434",
            ] {
                assert_eq!(
                    policy(Bound::hosted("lmstudio", destination)),
                    NEUTRALIZE,
                    "{destination}"
                );
            }
        }

        /// Ollama and llama.cpp render the chat template on their own server,
        /// wherever that server runs, so their names neutralise on any host.
        #[test]
        fn the_local_engines_neutralise_wherever_they_run() {
            for name in ["ollama", "llamacpp", " Ollama ", "ollama@lab-gpu"] {
                assert_eq!(
                    policy(Bound::hosted(name, "http://10.0.0.5:11434")),
                    NEUTRALIZE,
                    "{name}"
                );
            }
        }

        /// A lead/worker composite names no inner provider and may switch
        /// sides between turns, so it is treated as local.
        #[test]
        fn a_lead_worker_pair_fails_closed() {
            let pair = Bound {
                pair: true,
                ..Bound::hosted("anthropic", "https://api.anthropic.com")
            };
            assert_eq!(policy(pair), NEUTRALIZE);
        }

        /// The decision-bound wrapper folds a chat's decision models into its
        /// tier and affiliation, so it is judged by the language model it wraps.
        #[test]
        fn the_decision_bound_wrapper_is_judged_by_its_language_model() {
            let local: Arc<dyn Provider> = Arc::new(Bound {
                name: "lab_ollama",
                local: true,
                ..Bound::default()
            });
            assert_eq!(policy(Bound::wrapping(local)), NEUTRALIZE);
            let hosted: Arc<dyn Provider> =
                Arc::new(Bound::hosted("anthropic", "https://api.anthropic.com"));
            assert_eq!(policy(Bound::wrapping(hosted)), PRESERVE);
        }

        #[test]
        fn a_wrapper_chain_too_deep_to_follow_fails_closed() {
            let chain = |depth: usize| {
                let mut provider: Arc<dyn Provider> =
                    Arc::new(Bound::hosted("anthropic", "https://api.anthropic.com"));
                for _ in 0..depth {
                    provider = Arc::new(Bound::wrapping(provider));
                }
                provider
            };
            assert_eq!(
                SpecialTokenPolicy::for_bound_provider(chain(3).as_ref()),
                PRESERVE
            );
            assert_eq!(
                SpecialTokenPolicy::for_bound_provider(chain(64).as_ref()),
                NEUTRALIZE
            );
        }
    }
}
