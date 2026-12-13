use crate::providers::base::ProviderMetadata;
use crate::providers::canonical::maybe_get_canonical_model;

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderModelPricing {
    pub input_token_cost: f64,
    pub output_token_cost: f64,
    /// Cost **per token** of an input token served from the prompt cache, or
    /// `None` when the model has no separate cache-read rate. Same units as
    /// `input_token_cost`.
    pub cache_read_cost: Option<f64>,
    /// Cost **per token** of an input token written to the prompt cache, or
    /// `None`. Same units as `input_token_cost`.
    pub cache_write_cost: Option<f64>,
    pub currency: String,
    pub context_length: Option<u32>,
}

impl ProviderModelPricing {
    fn usd_per_million(input: f64, output: f64, context_length: u32) -> Self {
        Self {
            input_token_cost: input / 1_000_000.0,
            output_token_cost: output / 1_000_000.0,
            cache_read_cost: None,
            cache_write_cost: None,
            currency: "$".to_string(),
            context_length: Some(context_length),
        }
    }

    /// Anthropic-style pricing with prompt caching. Cache read is billed at
    /// **0.1x** the input rate and cache creation (write) at **1.25x**, the
    /// standard Claude multipliers (applied identically to Claude-on-Bedrock).
    fn usd_per_million_cached(input: f64, output: f64, context_length: u32) -> Self {
        Self::usd_per_million_with_cache(input, output, context_length, 0.1, 1.25)
    }

    /// Prompt-cached pricing with explicit multipliers of the input rate, for
    /// models that break the 0.1x / 1.25x convention. Anthropic's price sheet
    /// (checked 2026-09-25) bills cache hits at **0.05x** on Opus 5.5 and
    /// **0.025x** on Fable 5.1 / Mythos 5.1; their 5-minute writes stay 1.25x.
    fn usd_per_million_with_cache(
        input: f64,
        output: f64,
        context_length: u32,
        cache_read_multiplier: f64,
        cache_write_multiplier: f64,
    ) -> Self {
        Self {
            input_token_cost: input / 1_000_000.0,
            output_token_cost: output / 1_000_000.0,
            cache_read_cost: Some(input * cache_read_multiplier / 1_000_000.0),
            cache_write_cost: Some(input * cache_write_multiplier / 1_000_000.0),
            currency: "$".to_string(),
            context_length: Some(context_length),
        }
    }
}

/// Dollar cost of one turn including its cache buckets, plus a flag when the
/// model is priced but its cache tokens could not be (no cache rate on file).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnCost {
    pub cost: f64,
    /// `true` when this turn had cache tokens but the model has no cache pricing,
    /// so those tokens are **excluded** from `cost` (a lower bound, not exact).
    pub cache_excluded: bool,
    /// `true` when the tokens were priced at the model's long-context rate
    /// ([`LongContextTier`]).
    pub long_context: bool,
}

/// A higher price selected by the request's whole prompt: fresh input plus
/// cache read plus cache write. The whole request bills at the multiplied
/// rates, including when the provider makes the threshold inclusive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LongContextTier {
    pub threshold_prompt_tokens: i64,
    pub inclusive_threshold: bool,
    pub input_multiplier: f64,
    pub output_multiplier: f64,
    pub cache_read_multiplier: f64,
    pub cache_write_multiplier: f64,
}

impl LongContextTier {
    /// Whether a request with this prompt size pays the tier.
    pub fn applies_to_prompt(&self, prompt_tokens: i64) -> bool {
        prompt_tokens > self.threshold_prompt_tokens
            || (self.inclusive_threshold && prompt_tokens == self.threshold_prompt_tokens)
    }

    /// Whether requests in `band` ([`prompt_band`]) pay the tier. Exact
    /// because every tier's threshold is one of [`LONG_CONTEXT_THRESHOLDS`]:
    /// a band starts at each tier's first billed prompt size, preserving the
    /// provider's inclusive or exclusive boundary.
    pub fn applies_to_band(&self, band: i64) -> bool {
        band > 0 && band >= self.threshold_prompt_tokens
    }

    /// `pricing` at this tier's rates.
    pub fn apply(&self, pricing: &ProviderModelPricing) -> ProviderModelPricing {
        ProviderModelPricing {
            input_token_cost: pricing.input_token_cost * self.input_multiplier,
            output_token_cost: pricing.output_token_cost * self.output_multiplier,
            cache_read_cost: pricing
                .cache_read_cost
                .map(|rate| rate * self.cache_read_multiplier),
            cache_write_cost: pricing
                .cache_write_cost
                .map(|rate| rate * self.cache_write_multiplier),
            currency: pricing.currency.clone(),
            context_length: pricing.context_length,
        }
    }
}

/// Every threshold any [`LongContextTier`] uses, ascending. The usage ledger
/// groups requests into bands at these sizes ([`prompt_band`]), so a tier with
/// a threshold missing here would be priced wrong; a test checks every tier.
pub const LONG_CONTEXT_THRESHOLDS: [i64; 3] = [100_000, 200_000, 272_000];

/// The largest billed threshold in [`LONG_CONTEXT_THRESHOLDS`], or 0. xAI's
/// 200K boundary is inclusive; the others are exclusive. The SQL twin is
/// `prompt_band_sql!` in `session::session_manager`.
pub fn prompt_band(prompt_tokens: i64) -> i64 {
    LONG_CONTEXT_THRESHOLDS
        .iter()
        .rev()
        .find(|threshold| {
            prompt_tokens > **threshold
                || (**threshold == XAI_LONG_CONTEXT.threshold_prompt_tokens
                    && prompt_tokens == **threshold)
        })
        .copied()
        .unwrap_or(0)
}

/// OpenAI's long-context column: prompts over 272K input tokens pay 2x input,
/// 2x cached input and 1.5x output for the whole request. Source: OpenAI's
/// pricing page ("Long context: >272K input tokens") and the GPT-5.6 Sol model
/// page ("priced at 2x input and 1.5x output for the full request"), read
/// 2026-11-10. Cache writes take the input multiplier, since they are billed
/// as a multiple of the uncached input rate.
const OPENAI_LONG_CONTEXT: LongContextTier = LongContextTier {
    threshold_prompt_tokens: 272_000,
    inclusive_threshold: false,
    input_multiplier: 2.0,
    output_multiplier: 1.5,
    cache_read_multiplier: 2.0,
    cache_write_multiplier: 2.0,
};

/// xAI's pricing sheet selects its long card at >=200K prompt tokens, including
/// Grok 4.3/4.20 and Build (https://docs.x.ai/developers/pricing.md, 2026-11-18).
const XAI_LONG_CONTEXT: LongContextTier = LongContextTier {
    threshold_prompt_tokens: 200_000,
    inclusive_threshold: true,
    input_multiplier: 2.0,
    output_multiplier: 2.0,
    cache_read_multiplier: 2.0,
    cache_write_multiplier: 2.0,
};

/// Claude Haiku 5.5's second rate card: $0.10 / $0.50 per MTok for a prompt of
/// 100K tokens or fewer and $0.50 / $2.50 above that, for the whole request
/// (Anthropic's Haiku 5.5 model and migration pages, read 2026-11-12). Cache
/// reads (0.1x) and 5-minute writes (1.25x) are multiples of the input rate on
/// either card, so all four rates take the same 5x. It is billed wherever
/// [`claude_family_pricing`] prices the model, Versa API Bedrock included:
/// that provider bills Anthropic's first-party rates, and Versa's own rate for
/// Haiku 5.5 is unconfirmed. "Longer than 100K" is modelled as "above", so a
/// prompt of exactly 100,000 reads the short card.
const HAIKU_5_5_LONG_CONTEXT: LongContextTier = LongContextTier {
    threshold_prompt_tokens: 100_000,
    inclusive_threshold: false,
    input_multiplier: 5.0,
    output_multiplier: 5.0,
    cache_read_multiplier: 5.0,
    cache_write_multiplier: 5.0,
};

/// The providers whose Claude ids [`claude_family_pricing`] prices. Kept beside
/// `explicit_provider_model_pricing`'s Claude arm, which names the same set.
fn prices_with_claude_family(provider: &str) -> bool {
    matches!(
        provider,
        "anthropic" | "claude" | "bedrock" | "aws_bedrock" | "aws-bedrock" | "versa_bedrock"
    )
}

/// The GPT models OpenAI's price sheet gives a long-context column (read
/// 2026-11-18). GPT6.1/6.2 cache reads are 0.05x; earlier rows use 0.1x.
/// `gpt-5.6` is OpenAI's alias for `gpt-5.6-sol`.
const OPENAI_TIERED_GPT_MODELS: &[&str] = &[
    "gpt-5.4",
    "gpt-5.5",
    "gpt-5.6",
    "gpt-5.6-sol",
    "gpt-5.6-terra",
    "gpt-5.6-luna",
    "gpt-6-sol",
    "gpt-6-astra",
    "gpt-6-luna",
    "gpt-6.1-sol",
    "gpt-6.1-terra",
    "gpt-6.2-astra",
    "gpt-6.2-sol",
];

fn is_november_gpt(model: &str) -> bool {
    matches!(
        without_date_suffix(model),
        "gpt-6.1-sol" | "gpt-6.1-terra" | "gpt-6.2-astra" | "gpt-6.2-sol"
    )
}

/// The providers that bill OpenAI's GPT models at OpenAI's list structure:
/// OpenAI itself, Azure OpenAI and UCSF Versa's Azure gateway.
fn bills_openai_list_structure(provider: &str) -> bool {
    matches!(provider, "openai" | "azure_openai" | "versa_azure")
}

/// `model` without a trailing `-YYYY-MM-DD` deployment date, so Azure's dated
/// deployment names (`gpt-5.6-sol-2026-07-09`) match their model.
fn without_date_suffix(model: &str) -> &str {
    let Some(split) = model.len().checked_sub(11) else {
        return model;
    };
    let (Some(head), Some(tail)) = (model.get(..split), model.get(split..)) else {
        return model;
    };
    let t = tail.as_bytes();
    let dated = t[0] == b'-'
        && t[5] == b'-'
        && t[8] == b'-'
        && [1, 2, 3, 4, 6, 7, 9, 10]
            .iter()
            .all(|&i| t[i].is_ascii_digit());
    if dated && !head.is_empty() {
        head
    } else {
        model
    }
}

/// The tiered GPT model `model` names on an OpenAI-structured provider.
fn openai_tiered_gpt(provider: &str, model: &str) -> Option<&'static str> {
    let base = without_date_suffix(if provider == "openrouter" {
        model.strip_prefix("openai/")?
    } else {
        model
    });
    if is_november_gpt(base) {
        if !matches!(provider, "openai" | "openrouter") {
            return None;
        }
    } else if !bills_openai_list_structure(provider) {
        return None;
    }
    OPENAI_TIERED_GPT_MODELS
        .iter()
        .find(|known| known.eq_ignore_ascii_case(base))
        .copied()
}

/// The long-context tier `(provider, model)` bills, or `None` when it has a
/// single rate (or the tier is not confirmed). Only tiers confirmed against a
/// published price sheet are listed.
pub fn long_context_tier(provider: &str, model: &str) -> Option<LongContextTier> {
    let provider = super::provider_profiles::canonical_provider_name(provider).to_ascii_lowercase();
    let model = model.to_ascii_lowercase();
    if openai_tiered_gpt(&provider, &model).is_some() {
        return Some(OPENAI_LONG_CONTEXT);
    }
    if prices_with_claude_family(&provider) && claude_version(&model) == Some(("haiku", 5, Some(5)))
    {
        return Some(HAIKU_5_5_LONG_CONTEXT);
    }
    match (provider.as_str(), model.as_str()) {
        ("openrouter", "anthropic/claude-haiku-5.5") => Some(HAIKU_5_5_LONG_CONTEXT),
        (
            "xai" | "x-ai",
            "grok-4.7"
            | "grok-4.6"
            | "grok-4.5"
            | "grok-4.3"
            | "grok-4.3-latest"
            | "grok-latest"
            | "grok-4.20-0309-reasoning"
            | "grok-4.20-0309-non-reasoning"
            | "grok-4.20-multi-agent-0309"
            | "grok-build-0.1",
        ) => Some(XAI_LONG_CONTEXT),
        _ => None,
    }
}

/// Fill in OpenAI's published cache rates where the resolved price has none.
/// The canonical catalog and provider metadata carry no cache rates, so every
/// cached token of a GPT-5.4+ request was left out of its cost. Cache read is
/// 0.1x input on earlier tiered models and 0.05x on GPT6.1/6.2; cache write is
/// 1.25x input on GPT5.6 and GPT6.1/6.2
/// (OpenAI's Sol model page; Azure lists $6.25 on $5, $2.50 on $2 and $0.25
/// on $0.20 for Sol, Terra and Luna). OpenAI's usage reports no cache-write
/// bucket today, so the write rate prices nothing until one appears.
fn with_openai_cache_rates(
    provider: &str,
    model: &str,
    mut pricing: ProviderModelPricing,
) -> ProviderModelPricing {
    let Some(base) = openai_tiered_gpt(provider, model) else {
        return pricing;
    };
    if pricing.cache_read_cost.is_none() {
        pricing.cache_read_cost =
            Some(pricing.input_token_cost * if is_november_gpt(base) { 0.05 } else { 0.1 });
    }
    if pricing.cache_write_cost.is_none() && (base.starts_with("gpt-5.6") || is_november_gpt(base))
    {
        pricing.cache_write_cost = Some(pricing.input_token_cost * 1.25);
    }
    pricing
}

/// The prompt size of one request from its disjoint buckets.
pub fn prompt_tokens(input_tokens: i64, cache_read_tokens: i64, cache_creation_tokens: i64) -> i64 {
    input_tokens.max(0) + cache_read_tokens.max(0) + cache_creation_tokens.max(0)
}

/// [`cost_with_pricing`] at the tier's rates when `long_context` is set and
/// the model has a tier. `long_context` says every request behind the tokens
/// was above the tier's threshold (one request, or one prompt band).
pub fn cost_with_tier(
    pricing: &ProviderModelPricing,
    tier: Option<&LongContextTier>,
    long_context: bool,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
) -> TurnCost {
    match tier.filter(|_| long_context) {
        Some(tier) => TurnCost {
            long_context: true,
            ..cost_with_pricing(
                &tier.apply(pricing),
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_creation_tokens,
            )
        },
        None => cost_with_pricing(
            pricing,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_creation_tokens,
        ),
    }
}

/// Dollar cost of ONE provider request, cache buckets and long-context tier
/// included. `None` when the pair is unpriced. Sync, so it uses
/// [`provider_model_pricing`] (the BR-35 budget and other sync callers).
pub fn request_cost(
    provider: &str,
    model: &str,
    usage: &crate::providers::base::Usage,
) -> Option<TurnCost> {
    let pricing = provider_model_pricing(provider, model)?;
    let input = i64::from(usage.input_tokens.unwrap_or(0).max(0));
    let output = i64::from(usage.output_tokens.unwrap_or(0).max(0));
    let cache_read = i64::from(usage.cache_read_input_tokens.unwrap_or(0).max(0));
    let cache_creation = i64::from(usage.cache_creation_input_tokens.unwrap_or(0).max(0));
    let tier = long_context_tier(provider, model);
    let long = tier.is_some_and(|tier| {
        tier.applies_to_prompt(prompt_tokens(input, cache_read, cache_creation))
    });
    Some(cost_with_tier(
        &pricing,
        tier.as_ref(),
        long,
        input,
        output,
        cache_read,
        cache_creation,
    ))
}

/// Dollar cost of a turn (or a rollup of turns) for one `(provider, model)`,
/// or `None` when the pair has no known pricing.
///
/// `input_token_cost` / `output_token_cost` are the currency's cost **per
/// token** (`usd_per_million` already divided the per-million rate by 1e6), so
/// the cost is simply `tokens * per-token-cost`. This is the single shared
/// definition of "what a turn costs" — the server usage report, the summary
/// gauge, and any future caller price identically through it.
pub fn model_cost(
    provider: &str,
    model: &str,
    input_tokens: i64,
    output_tokens: i64,
) -> Option<f64> {
    let pricing = provider_model_pricing(provider, model)?;
    Some(
        input_tokens as f64 * pricing.input_token_cost
            + output_tokens as f64 * pricing.output_token_cost,
    )
}

/// Dollar cost of a turn (or rollup) including its cache buckets. `None` when the
/// `(provider, model)` pair is unpriced. When the pair IS priced but has no cache
/// rate and the turn carried cache tokens, those tokens are left out of the cost
/// and `cache_excluded` is set so callers can flag the figure as a lower bound.
///
/// The buckets are the disjoint counts from `Usage`: `input_tokens` is fresh
/// (non-cached) input, and `cache_read` / `cache_creation` are additive.
///
/// Flat: no long-context tier, because a rollup of many requests has no single
/// prompt size. Price one request with [`request_cost`].
pub fn model_cost_with_cache(
    provider: &str,
    model: &str,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
) -> Option<TurnCost> {
    let pricing = provider_model_pricing(provider, model)?;
    Some(cost_with_pricing(
        &pricing,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_creation_tokens,
    ))
}

pub fn cost_with_pricing(
    pricing: &ProviderModelPricing,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
) -> TurnCost {
    let mut cost = input_tokens as f64 * pricing.input_token_cost
        + output_tokens as f64 * pricing.output_token_cost;
    let mut cache_excluded = false;

    if cache_read_tokens > 0 {
        match pricing.cache_read_cost {
            Some(rate) => cost += cache_read_tokens as f64 * rate,
            None => cache_excluded = true,
        }
    }
    if cache_creation_tokens > 0 {
        match pricing.cache_write_cost {
            Some(rate) => cost += cache_creation_tokens as f64 * rate,
            None => cache_excluded = true,
        }
    }

    TurnCost {
        cost,
        cache_excluded,
        long_context: false,
    }
}

pub fn provider_model_pricing(provider: &str, model: &str) -> Option<ProviderModelPricing> {
    let provider = super::provider_profiles::canonical_provider_name(provider).to_ascii_lowercase();
    let model = model.to_ascii_lowercase();
    if let Some(live) = crate::providers::live_catalog::pricing(&provider, &model) {
        return Some(live);
    }
    let explicit = explicit_provider_model_pricing(&provider, &model);

    if explicit.is_some() || blocks_fallback_pricing(&provider) {
        return explicit;
    }

    canonical_model_pricing(&provider, &model)
        .map(|pricing| with_openai_cache_rates(&provider, &model, pricing))
}

pub async fn resolved_provider_model_pricing(
    provider: &str,
    model: &str,
) -> Option<ProviderModelPricing> {
    let provider = super::provider_profiles::canonical_provider_name(provider).to_ascii_lowercase();
    let model = model.to_ascii_lowercase();
    let metadata = crate::providers::providers()
        .await
        .into_iter()
        .find(|(metadata, _)| metadata.name.eq_ignore_ascii_case(&provider))
        .map(|(metadata, _)| metadata);
    resolve_pricing_with_metadata(&provider, &model, metadata.as_ref())
}

/// Resolution order for the async path: a live provider catalog
/// (`providers::live_catalog`, Baseten today) → hardcoded-only providers
/// ([`blocks_fallback_pricing`]) → provider metadata → the explicit override
/// table → the canonical catalog. The sync path checks the live catalog first
/// too, so the two agree while one is in force. Provider metadata outranks the
/// explicit sync table so a declarative provider's JSON (e.g.
/// `providers/declarative/moonshot.json`) stays authoritative here; the sync
/// table in this file serves sync-only callers (CLI cost line, BR-35 budget)
/// and models the metadata doesn't price. The
/// `moonshot_sync_pricing_matches_declarative_metadata` drift guard keeps
/// the two sources aligned. `provider` and `model` are already lowercased.
fn resolve_pricing_with_metadata(
    provider: &str,
    model: &str,
    metadata: Option<&ProviderMetadata>,
) -> Option<ProviderModelPricing> {
    if let Some(live) = crate::providers::live_catalog::pricing(provider, model) {
        return Some(live);
    }
    let explicit = explicit_provider_model_pricing(provider, model);
    if blocks_fallback_pricing(provider) {
        return explicit;
    }

    if let Some(pricing) =
        metadata.and_then(|metadata| pricing_from_provider_metadata(metadata, model))
    {
        return Some(with_openai_cache_rates(
            provider,
            model,
            with_cache_rates_from(pricing, explicit.as_ref()),
        ));
    }

    if explicit.is_some() {
        return explicit;
    }

    canonical_model_pricing(provider, model)
        .map(|pricing| with_openai_cache_rates(provider, model, pricing))
}

/// Declarative metadata carries input and output rates but no cache rates,
/// so a model priced there would leave every cached token out of its cost
/// (`cost_with_pricing` excludes cache tokens it has no rate for). Take the
/// cache rates from the explicit table, but only when that table agrees on
/// the input and output rates, so a table that has drifted from the JSON
/// never lends it a cache rate meant for different prices.
pub(crate) fn with_cache_rates_from(
    mut pricing: ProviderModelPricing,
    explicit: Option<&ProviderModelPricing>,
) -> ProviderModelPricing {
    let same_rate = |a: f64, b: f64| (a - b).abs() < 1e-15;
    if let Some(explicit) = explicit {
        if same_rate(pricing.input_token_cost, explicit.input_token_cost)
            && same_rate(pricing.output_token_cost, explicit.output_token_cost)
            && pricing.currency == explicit.currency
        {
            pricing.cache_read_cost = pricing.cache_read_cost.or(explicit.cache_read_cost);
            pricing.cache_write_cost = pricing.cache_write_cost.or(explicit.cache_write_cost);
        }
    }
    pricing
}

pub fn pricing_from_provider_metadata(
    metadata: &ProviderMetadata,
    model: &str,
) -> Option<ProviderModelPricing> {
    let model = metadata
        .known_models
        .iter()
        .find(|candidate| candidate.name.eq_ignore_ascii_case(model))?;
    Some(ProviderModelPricing {
        input_token_cost: model.input_token_cost?,
        output_token_cost: model.output_token_cost?,
        cache_read_cost: None,
        cache_write_cost: None,
        currency: model.currency.clone().unwrap_or_else(|| "$".to_string()),
        context_length: u32::try_from(model.context_limit).ok(),
    })
}

fn explicit_provider_model_pricing(provider: &str, model: &str) -> Option<ProviderModelPricing> {
    match provider {
        "openrouter" => openrouter_pricing(model),
        "groq" => groq_pricing(model),
        "zai" | "z.ai" | "z-ai" => zai_pricing(model),
        "xiaomi_mimo" | "xiaomi-mimo" | "xiaomi" => xiaomi_mimo_pricing(model),
        "custom_deepseek" | "deepseek" => deepseek_pricing(model),
        "moonshot" | "moonshotai" => moonshot_pricing(model),
        "baseten" => baseten_pricing(model),
        "baseten_decision" => baseten_decision_pricing(model),
        "inception" => inception_pricing(model),
        "google" => google_pricing_at(model, chrono::Utc::now().date_naive()),
        "mistral" | "mistralai" => mistral_pricing(model),
        "xai" | "x-ai" => xai_pricing(model),
        // Claude, natively and on Bedrock. Bedrock also serves non-Anthropic
        // models (Titan, Llama, …); `claude_family_pricing` returns None for
        // those, leaving them correctly unpriced.
        //
        // `versa_bedrock` is the same Bedrock ids through UCSF's gateway. Until
        // 2026-10-05 it fell through to the canonical catalog, which cannot
        // map a dated Bedrock id, so the Opus 4.5 and Haiku 4.5 it offers were
        // unpriced and the rest carried no cache rates.
        // The same set as `prices_with_claude_family`, which a test keeps in step.
        "anthropic" | "claude" | "bedrock" | "aws_bedrock" | "aws-bedrock" | "versa_bedrock" => {
            if claude_version(model) == Some(("fable", 5, Some(2)))
                && !matches!(provider, "anthropic" | "claude")
            {
                None
            } else {
                claude_family_pricing(model)
            }
        }
        _ => None,
    }
}

fn blocks_fallback_pricing(provider: &str) -> bool {
    matches!(
        provider,
        "anthropic"
            | "claude"
            | "bedrock"
            | "aws_bedrock"
            | "aws-bedrock"
            | "ollama"
            | "llamacpp"
            | "github_copilot"
            // The last four are the CLI-agent providers, and they are here for
            // two different reasons. `codex` and `claude_code` are live
            // providers that are deliberately unpriced: they drive the user's
            // own installed CLI on the user's own subscription, so Biorouter
            // never sees a metered rate and any per-token figure would be
            // fabricated. `gemini_cli` and `cursor_agent` no longer exist, and
            // stay only because this function is keyed on a provider-name
            // *string*: `session_manager::resolve_grain_pricing` feeds it
            // `row.provider` straight out of stored usage rows, so a row
            // written while those two were wired up still says `gemini_cli`.
            // Either way, drop the entry and `canonical_model_pricing` invents
            // a price from the catalog for a run that billed a subscription.
            // Same reason as the guessed Claude tier below: a made-up rate
            // makes a partial report look exact and can misstate a budget.
            | "codex"
            | "claude_code"
            | "gemini_cli"
            | "cursor_agent"
            // The decision providers. `baseten_decision` has its own table
            // (`baseten_decision_pricing`) and a slug it lacks is unknown, not
            // a catalog price. `ollama_decision` stays unpriced exactly like
            // `ollama`: a local model has no meter and a cloud tag bills an
            // ollama.com subscription, so a tag shaped like a catalog model
            // (`qwen-2.5-0.5b`) must not be given that model's list price.
            // `llamacpp_decision` is the bundled Llama Server on this
            // computer, unmetered like `llamacpp`.
            | "baseten_decision"
            | "ollama_decision"
            | "llamacpp_decision"
    )
}

fn canonical_model_pricing(provider: &str, model: &str) -> Option<ProviderModelPricing> {
    if newly_unverified_hosted_price(provider, model) {
        return None;
    }
    let canonical = maybe_get_canonical_model(provider, model)?;
    Some(ProviderModelPricing {
        input_token_cost: canonical.pricing.prompt?,
        output_token_cost: canonical.pricing.completion?,
        cache_read_cost: None,
        cache_write_cost: None,
        currency: "$".to_string(),
        context_length: u32::try_from(canonical.context_length).ok(),
    })
}

/// Capability mapping may identify a hosted model without establishing the
/// host's bill. Keep existing historical cards; new hosted choices need their
/// own rate metadata rather than a first-party retail fallback.
fn newly_unverified_hosted_price(provider: &str, model: &str) -> bool {
    if !matches!(
        provider,
        "azure_openai"
            | "versa_azure"
            | "gcp_vertex_ai"
            | "databricks"
            | "tetrate"
            | "bedrock"
            | "aws_bedrock"
            | "aws-bedrock"
            | "versa_bedrock"
    ) {
        return false;
    }
    let model = model.strip_prefix("databricks-").unwrap_or(model);
    let model = model
        .strip_prefix("openai/")
        .or_else(|| model.strip_prefix("google/"))
        .unwrap_or(model);
    is_november_gpt(model)
        || matches!(model, "gpt-6-1-sol" | "gpt-6-1-terra")
        || matches!(
            model,
            "gemini-4-hydrogen" | "gemini-4-argon" | "gemini-4-carbon" | "gemini-4-neon"
        )
        || matches!(
            claude_version(model),
            Some(("fable", 5, Some(2))) | Some(("sonnet" | "haiku", 5, Some(5)))
        )
}

/// First-party Claude list prices (USD per MTok), applied to the Claude API
/// and to Claude on Bedrock. Source: Anthropic's pricing page,
/// <https://platform.claude.com/docs/en/about-claude/pricing>, checked
/// 2026-09-25. `model` is already lowercased by the caller.
///
/// Matched on the parsed `(family, major, minor)` version rather than by
/// substring, because the substring match is what priced this table wrong
/// until 2026-09-25: `"opus-5"` is inside `claude-opus-5-5` (so Opus 5.5
/// billed at Opus 5's $5/$25), `"fable-5"` is inside `claude-fable-5-1`, and
/// the bare `"opus"` / `"haiku"` / `"sonnet"` catch-alls put Opus 4.5-4.8 on
/// Opus 4.1's legacy $15/$75 tier, Haiku 4.5 on Haiku 3.5's $0.80/$4, and
/// Sonnet 5 and 4.6 on $3/$15 with a 200K window. [`claude_version`]
/// reads native ids (`claude-opus-4-5-20251101`), Bedrock ids
/// (`us.anthropic.claude-opus-4-8`, `anthropic.claude-opus-4-20250514-v1:0`),
/// dotted spellings (`claude-opus-4.8`) and the Claude 3 word order
/// (`claude-3-5-haiku`) alike.
///
/// Never infer a price for an unknown Claude tier: a version this table does
/// not list (a future `claude-opus-5-6`, `claude-mythos-preview`) is `None`.
/// A guessed price makes a partial report look exact and silently misstates a
/// user's budget.
///
/// Bedrock's regional endpoints carry a 10% premium over global ones for
/// Claude Sonnet 4.5, Haiku 4.5, Opus 4.5 and every later model. The id does
/// say which one ran (`global.anthropic.…` is global; the `us.` / `eu.` /
/// `jp.` / `au.` / `apac.` geo profiles and a bare in-region `anthropic.…` id
/// are regional), but the premium is deliberately NOT modelled: every Bedrock
/// id bills the first-party rate here, so a turn on a regional or geo profile
/// reads about 9% low. An application inference-profile ARN names no model at
/// all and stays unpriced.
fn claude_family_pricing(model: &str) -> Option<ProviderModelPricing> {
    if !model.contains("claude") {
        return None;
    }
    let cached = ProviderModelPricing::usd_per_million_cached;
    let with_cache = ProviderModelPricing::usd_per_million_with_cache;
    let pricing = match claude_version(model)? {
        ("fable", 5, Some(2)) => with_cache(8.0, 40.0, 1_000_000, 0.025, 1.25),
        // Fable 5.1 / Mythos 5.1: cache hits at 0.025x ($0.25), not 0.1x.
        ("fable" | "mythos", 5, Some(1)) => with_cache(10.0, 50.0, 1_000_000, 0.025, 1.25),
        ("fable" | "mythos", 5, None) => cached(10.0, 50.0, 1_000_000),
        // Opus 5.5 (GA 2026-09-22) undercuts Opus 5, and its cache hits are
        // 0.05x ($0.20).
        ("opus", 5, Some(5)) => with_cache(4.0, 20.0, 1_000_000, 0.05, 1.25),
        ("opus", 5, None) => cached(5.0, 25.0, 1_000_000),
        ("opus", 4, Some(6..=8)) => cached(5.0, 25.0, 1_000_000),
        ("opus", 4, Some(5)) => cached(5.0, 25.0, 200_000),
        // Opus 4 / 4.1 and Claude 3 Opus: the legacy tier. All three are
        // retired on the Claude API; Opus 4.1 is still served on Bedrock and
        // Google Cloud and Opus 4 on Google Cloud, and stored usage names all
        // three.
        ("opus", 4, None | Some(0 | 1)) | ("opus", 3, None) => cached(15.0, 75.0, 200_000),
        // Sonnet 5's $2/$10 launch price is now its standard price: the
        // increase to $3/$15 scheduled for 2026-09-01 was cancelled.
        ("sonnet", 5, None) => cached(2.0, 10.0, 1_000_000),
        // Sonnet 5.5 keeps Sonnet 5's $2/$10; cache hits are 0.05x ($0.10).
        ("sonnet", 5, Some(5)) => with_cache(2.0, 10.0, 1_000_000, 0.05, 1.25),
        ("sonnet", 4, Some(6)) => cached(3.0, 15.0, 1_000_000),
        ("sonnet", 4, None | Some(0 | 5)) | ("sonnet", 3, None | Some(5 | 7)) => {
            cached(3.0, 15.0, 200_000)
        }
        // Haiku 5.5 has two rate cards chosen by the prompt's length: $0.10 /
        // $0.50 for 100K tokens or fewer, $0.50 / $2.50 above that (cache
        // reads 0.1x input, 5-minute writes 1.25x). This row is the short
        // card; `HAIKU_5_5_LONG_CONTEXT` carries the long one per request.
        ("haiku", 5, Some(5)) => with_cache(0.10, 0.50, 1_000_000, 0.1, 1.25),
        ("haiku", 4, Some(5)) => cached(1.0, 5.0, 200_000),
        ("haiku", 3, Some(5)) => cached(0.80, 4.0, 200_000),
        ("haiku", 3, None) => cached(0.25, 1.25, 200_000),
        _ => return None,
    };
    Some(pricing)
}

/// The `(family, major, minor)` a Claude model id names, e.g.
/// `claude-opus-4-5-20251101` → `("opus", 4, Some(5))`,
/// `us.anthropic.claude-opus-5-5` → `("opus", 5, Some(5))`,
/// `claude-sonnet-4-20250514` → `("sonnet", 4, None)` and
/// `claude-3-5-haiku-20241022` → `("haiku", 3, Some(5))`.
///
/// The id is split on every non-alphanumeric character, so `.`, `-`, `@` and
/// `:` all separate tokens and the dotted and dashed spellings read the same.
/// A version number is a token of one or two digits: an eight-digit snapshot
/// date (`20250514`) is never mistaken for a minor version. `None` when the id
/// names no known family or carries no version at all.
fn claude_version(model: &str) -> Option<(&'static str, u32, Option<u32>)> {
    const FAMILIES: [&str; 5] = ["fable", "mythos", "opus", "sonnet", "haiku"];
    let version = |token: Option<&&str>| -> Option<u32> {
        token
            .filter(|t| (1..=2).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|t| t.parse().ok())
    };

    let tokens: Vec<&str> = model
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    let at = tokens.iter().position(|t| FAMILIES.contains(t))?;
    let family = FAMILIES.into_iter().find(|f| *f == tokens[at])?;

    // Claude 4 and later put the version after the family (`opus-4-5`).
    if let Some(major) = version(tokens.get(at + 1)) {
        return Some((family, major, version(tokens.get(at + 2))));
    }
    // Claude 3 put it before (`claude-3-5-haiku`, `claude-3-opus`).
    let before = |back: usize| at.checked_sub(back).and_then(|i| version(tokens.get(i)));
    match (before(2), before(1)) {
        (Some(major), Some(minor)) => Some((family, major, Some(minor))),
        (None, Some(major)) => Some((family, major, None)),
        _ => None,
    }
}

fn openrouter_pricing(model: &str) -> Option<ProviderModelPricing> {
    match model {
        "anthropic/claude-fable-5.2" => Some(ProviderModelPricing::usd_per_million_with_cache(
            8.0, 40.0, 1_000_000, 0.025, 1.25,
        )),
        "anthropic/claude-sonnet-5.5" => Some(ProviderModelPricing::usd_per_million_with_cache(
            2.0, 10.0, 1_000_000, 0.05, 1.25,
        )),
        "anthropic/claude-haiku-5.5" => Some(ProviderModelPricing::usd_per_million_cached(
            0.10, 0.50, 1_000_000,
        )),
        "moonshotai/kimi-k3.1-pro" => Some(ProviderModelPricing {
            cache_read_cost: Some(0.20 / 1_000_000.0),
            ..ProviderModelPricing::usd_per_million(0.2403, 8.4023, 1_048_576)
        }),
        "mistralai/mistral-large-4-0" => Some(ProviderModelPricing {
            cache_read_cost: Some(0.07 / 1_000_000.0),
            ..ProviderModelPricing::usd_per_million(0.70, 2.10, 1_048_576)
        }),
        "google/gemini-4-hydrogen" => Some(ProviderModelPricing {
            cache_read_cost: Some(0.075 / 1_000_000.0),
            ..ProviderModelPricing::usd_per_million(1.50, 7.50, 1_048_576)
        }),
        "google/gemini-4-argon" | "google/gemini-4-carbon" => Some(ProviderModelPricing {
            cache_read_cost: Some(0.10 / 1_000_000.0),
            ..ProviderModelPricing::usd_per_million(2.00, 10.00, 1_048_576)
        }),
        "deepseek/deepseek-v4-flash" => {
            Some(ProviderModelPricing::usd_per_million(0.09, 0.18, 1_048_576))
        }
        "inception/mercury-2" => Some(ProviderModelPricing::usd_per_million(0.25, 0.75, 128_000)),
        "minimax/minimax-m3" => Some(ProviderModelPricing::usd_per_million(0.30, 1.20, 1_048_576)),
        // Both Kimi rows re-read from OpenRouter's /models on 2026-09-25: k2.6
        // now lists at Moonshot's own $0.95/$4.00, and k2.7-code dropped below it.
        "moonshotai/kimi-k2.6" => Some(ProviderModelPricing::usd_per_million(0.95, 4.00, 262_144)),
        "moonshotai/kimi-k2.7-code" => {
            Some(ProviderModelPricing::usd_per_million(0.6562, 3.30, 262_144))
        }
        "x-ai/grok-build-0.1" => Some(ProviderModelPricing::usd_per_million(1.00, 2.00, 256_000)),
        "xiaomi/mimo-v2.5" => Some(ProviderModelPricing::usd_per_million(
            0.105, 0.28, 1_048_576,
        )),
        "xiaomi/mimo-v2.5-pro" => Some(ProviderModelPricing::usd_per_million(
            0.435, 0.87, 1_048_576,
        )),
        "z-ai/glm-5.1" => Some(ProviderModelPricing::usd_per_million(0.966, 3.036, 202_752)),
        "z-ai/glm-5.2" => Some(ProviderModelPricing::usd_per_million(
            0.9086, 2.8556, 1_048_576,
        )),
        _ => None,
    }
}

fn groq_pricing(model: &str) -> Option<ProviderModelPricing> {
    match model {
        "openai/gpt-oss-120b" => Some(ProviderModelPricing::usd_per_million(0.15, 0.60, 131_072)),
        "openai/gpt-oss-20b" | "openai/gpt-oss-safeguard-20b" => {
            Some(ProviderModelPricing::usd_per_million(0.075, 0.30, 131_072))
        }
        // Qwen3.8 27B (Groq preview, the named replacement for qwen3.6-27b,
        // which Groq shut down on 2026-09-14): $0.80/$4.00, text + images.
        "qwen/qwen3.8-27b" => Some(ProviderModelPricing::usd_per_million(0.80, 4.00, 131_072)),
        // Both Llama rows left Groq's free and developer tiers on 2026-08-16
        // (enterprise contracts only now). Kept so stored usage stays priced.
        "llama-3.1-8b-instant" => Some(ProviderModelPricing::usd_per_million(0.05, 0.08, 131_072)),
        "llama-3.3-70b-versatile" => {
            Some(ProviderModelPricing::usd_per_million(0.59, 0.79, 131_072))
        }
        _ => None,
    }
}

fn zai_pricing(model: &str) -> Option<ProviderModelPricing> {
    match model {
        // GLM-5.3 (GA 2026-08-18) and its multimodal Flash sibling
        // (2026-08-26), per docs.z.ai's price sheet on 2026-09-25.
        "glm-5.3" => Some(ProviderModelPricing::usd_per_million(1.40, 4.40, 1_048_576)),
        "glm-5.3-flash" => Some(ProviderModelPricing::usd_per_million(0.15, 0.50, 1_048_576)),
        // FlashX (2026-09-18), the faster Flash; same price sheet.
        "glm-5.3-flashx" => Some(ProviderModelPricing::usd_per_million(0.37, 1.25, 1_048_576)),
        "glm-5.2" => Some(ProviderModelPricing::usd_per_million(1.40, 4.40, 1_048_576)),
        "glm-5.1" => Some(ProviderModelPricing::usd_per_million(1.40, 4.40, 202_752)),
        "glm-5" => Some(ProviderModelPricing::usd_per_million(1.00, 3.20, 200_000)),
        "glm-5-turbo" => Some(ProviderModelPricing::usd_per_million(1.20, 4.00, 200_000)),
        "glm-4.7" | "glm-4.6" => Some(ProviderModelPricing::usd_per_million(0.60, 2.20, 200_000)),
        // Same price as 4.6/4.7, but a 128K window (Z.ai's overview; the
        // registry's 131_072), not the 200K this row used to share with them.
        "glm-4.5" => Some(ProviderModelPricing::usd_per_million(0.60, 2.20, 131_072)),
        "glm-4.5-air" => Some(ProviderModelPricing::usd_per_million(0.20, 1.10, 131_072)),
        _ => None,
    }
}

fn xiaomi_mimo_pricing(model: &str) -> Option<ProviderModelPricing> {
    match model {
        // V2.6 (2026-09-22) is priced exactly like the V2.5 pair it replaces.
        // Xiaomi shuts V2.5 down on 2026-10-21 with no reroute; its rows stay
        // so stored usage is still priced.
        "mimo-v2.6-flash" => Some(ProviderModelPricing::usd_per_million(0.14, 0.28, 1_048_576)),
        "mimo-v2.6-pro" => Some(ProviderModelPricing::usd_per_million(
            0.435, 0.87, 1_048_576,
        )),
        "mimo-v2.5" => Some(ProviderModelPricing::usd_per_million(0.14, 0.28, 1_000_000)),
        "mimo-v2.5-pro" => Some(ProviderModelPricing::usd_per_million(
            0.435, 0.87, 1_000_000,
        )),
        _ => None,
    }
}

/// DeepSeek bills by time of day since 2026-08-16: the rates below are the
/// off-peak base rates, and the peak windows (weekdays 01:00-04:00 and
/// 06:00-10:00 UTC) cost exactly twice as much. Nothing here knows when a turn
/// ran, so a peak-hour turn reads at half its real cost. Source:
/// <https://api-docs.deepseek.com/quick_start/pricing>, checked 2026-09-25.
fn deepseek_pricing(model: &str) -> Option<ProviderModelPricing> {
    match model {
        // DeepSeek-V4.1-Flash (2026-09-10), called `deepseek-flash`: $0.15/$0.60
        // off-peak, $0.30/$1.20 peak.
        "deepseek-flash" => Some(ProviderModelPricing::usd_per_million(0.15, 0.60, 1_000_000)),
        // None of these three is a model of its own any more. deepseek-chat and
        // deepseek-reasoner were discontinued on 2026-07-24, and V4-Flash was
        // retired on 2026-09-10; that name is temporarily routed to V4.1-Flash
        // and billed at its rate. The rows stay so stored usage is priced.
        "deepseek-v4-flash" | "deepseek-chat" | "deepseek-reasoner" => {
            Some(ProviderModelPricing::usd_per_million(0.15, 0.60, 1_000_000))
        }
        // V4-Pro off-peak (peak $1.32/$3.96).
        "deepseek-v4-pro" => Some(ProviderModelPricing::usd_per_million(0.66, 1.98, 1_000_000)),
        _ => None,
    }
}

/// Direct Moonshot AI (Kimi) platform rates as `(model, $/MTok input,
/// $/MTok output, context)` for the models `providers/declarative/moonshot.json`
/// ships, verified against the Moonshot/Kimi platform price sheet
/// (2026-07, re-checked 2026-09-25). Without this table the sync path fell
/// through to the OpenRouter-derived canonical prices, which underpriced
/// k2.6/k2.7-code at the time.
///
/// Kept as data (not match arms) so the drift guard —
/// `config::declarative_providers::tests::moonshot_sync_pricing_matches_declarative_metadata`
/// — can enumerate it and fail when this table and moonshot.json diverge in
/// EITHER direction (a model added, removed, or repriced on one side only).
/// The async resolved path prefers the JSON metadata; this table serves
/// sync-only callers and is the async fallback.
pub(crate) const MOONSHOT_SYNC_PRICING: &[(&str, f64, f64, u32)] = &[
    ("kimi-k3.1-pro", 2.00, 10.00, 1_000_000),
    ("kimi-k3.1-pro-highspeed", 4.00, 20.00, 1_000_000),
    // GA 2026-07-16.
    ("kimi-k3", 3.00, 15.00, 1_048_576),
    ("kimi-k2.7-code", 0.95, 4.00, 262_144),
    ("kimi-k2.7-code-highspeed", 1.90, 8.00, 262_144),
    ("kimi-k2.6", 0.95, 4.00, 262_144),
];

/// Moonshot rows priced whether or not moonshot.json lists them, so the drift
/// guard checks them in one direction only: a row the JSON does list must
/// still match it exactly, but the JSON may leave a row out.
///
/// `kimi-k2.5` was discontinued on 2026-08-31 (it now answers "model not
/// found") and stays priced because stored usage rows still name it; requiring
/// it in the JSON would force a dead model back into the picker. A current
/// model belongs in [`MOONSHOT_SYNC_PRICING`] instead, so the guard covers it
/// both ways.
pub(crate) const MOONSHOT_UNLISTED_PRICING: &[(&str, f64, f64, u32)] =
    &[("kimi-k2.5", 0.60, 3.00, 262_144)];

fn moonshot_pricing(model: &str) -> Option<ProviderModelPricing> {
    MOONSHOT_SYNC_PRICING
        .iter()
        .chain(MOONSHOT_UNLISTED_PRICING)
        .find(|(name, _, _, _)| *name == model)
        .map(|&(_, input, output, context)| {
            let mut pricing = ProviderModelPricing::usd_per_million(input, output, context);
            if matches!(model, "kimi-k3.1-pro" | "kimi-k3.1-pro-highspeed") {
                pricing.cache_read_cost = Some(0.20 / 1_000_000.0);
                pricing.cache_write_cost = Some(input / 1_000_000.0);
            }
            pricing
        })
}

/// Baseten Model APIs rates as `(model, $/MTok input, $/MTok output, $/MTok
/// cached input, context)` for the models `providers/declarative/baseten.json`
/// ships, read from the `pricing` block of Baseten's `GET /v1/models` and
/// checked against https://www.baseten.co/pricing/ (2026-10-18). Model ids are
/// lowercased here because the sync path lowercases before lookup; the JSON
/// keeps Baseten's own casing, which the API requires.
///
/// `live_catalog::BUNDLED_CATALOG_AS_OF` records the day this table and the
/// JSON were read; move it with them, or a feed older than them stays in force.
///
/// The cached-input rate is not a fixed fraction of input (about 2% on
/// DeepSeek V4.1 Flash, 20% on the Nemotrons), so each row states it. GPT OSS
/// 120B has no cache discount: the API reports its cache read at the input
/// rate, and the pricing page lists none. There is no cache-write rate: the
/// OpenAI-format usage Baseten returns has no write bucket to bill. The
/// declarative JSON has no cache field, so the async path takes
/// these cache rates from this table ([`with_cache_rates_from`]); the drift
/// guard is
/// `config::declarative_providers::tests::baseten_sync_pricing_matches_declarative_metadata`.
pub(crate) const BASETEN_SYNC_PRICING: &[(&str, f64, f64, f64, u32)] = &[
    ("zai-org/glm-5.3", 1.40, 4.40, 0.14, 1_048_576),
    ("zai-org/glm-5.3-fast", 2.10, 6.60, 0.21, 1_048_576),
    ("zai-org/glm-5.3-flash", 0.15, 0.50, 0.03, 1_048_576),
    ("moonshotai/kimi-k3", 3.00, 15.00, 0.30, 1_048_576),
    // Baseten's own pricing page and exact /v1/models window, checked 2026-11-18.
    ("moonshotai/kimi-k3.1-pro", 2.00, 10.00, 0.20, 1_048_576),
    (
        "deepseek-ai/deepseek-v4.1-flash",
        0.30,
        1.20,
        0.007,
        1_048_576,
    ),
    (
        "deepseek-ai/deepseek-v4.1-flash-1017",
        0.30,
        1.20,
        0.007,
        1_048_576,
    ),
    (
        "deepseek-ai/deepseek-v4-pro-0813",
        1.32,
        3.96,
        0.132,
        1_048_576,
    ),
    ("meta-models/muse-spark-open", 1.25, 4.25, 0.15, 1_048_576),
    (
        "nvidia/nvidia-nemotron-3.5-super-vl-120b-a12b",
        0.20,
        0.50,
        0.04,
        1_048_576,
    ),
    (
        "nvidia/nvidia-nemotron-3-ultra-550b-a55b",
        0.60,
        2.40,
        0.12,
        202_800,
    ),
    ("openai/gpt-oss-120b", 0.10, 0.50, 0.10, 131_072),
];

fn baseten_pricing(model: &str) -> Option<ProviderModelPricing> {
    BASETEN_SYNC_PRICING
        .iter()
        .find(|(name, _, _, _, _)| *name == model)
        .map(
            |&(_, input, output, cache_read, context)| ProviderModelPricing {
                cache_read_cost: Some(cache_read / 1_000_000.0),
                ..ProviderModelPricing::usd_per_million(input, output, context)
            },
        )
}

/// Baseten's decision models, USD per million INPUT tokens, as the live feed
/// listed them on 2026-11-18. Output is billed at $0.00 (a decision model
/// answers with one token per question), and every one has a 16,384-token
/// window.
///
/// Kept out of [`BASETEN_SYNC_PRICING`] on purpose: these are not chat models,
/// the declarative JSON does not list them, and the drift guard
/// `baseten_sync_pricing_matches_declarative_metadata` would refuse them
/// there. `live_catalog::BUNDLED_DECISION_PRICING_AS_OF` records the day this
/// table was read; move it with the table.
///
/// The feed also lists cached input at $0.00, and System One reports only
/// input tokens, so a prompt prefix Baseten serves from its cache is billed
/// here at the full input rate: a small overstatement, never an understatement.
pub(crate) const BASETEN_DECISION_PRICING: &[(&str, f64)] = &[
    ("decision-models/baseten-joey-2b-latest", 0.01),
    ("decision-models/baseten-elephant-9b-latest", 0.035),
    ("decision-models/baseten-mammoth-27b-latest", 0.10),
];

/// Price of a `baseten_decision` model, named by its slug or its alias
/// (`joey-1`; a decision chat binds the alias, the decision log records the
/// slug). The live feed's price wins while one is in force, else the bundled
/// row. `model` is already lowercased.
fn baseten_decision_pricing(model: &str) -> Option<ProviderModelPricing> {
    use crate::providers::decision::catalog::{BASETEN_DECISION_CONTEXT, BASETEN_DECISION_MODELS};
    let slug = BASETEN_DECISION_MODELS
        .iter()
        .find(|known| known.name.eq_ignore_ascii_case(model))
        .map_or(model, |known| known.slug);
    let bundled = || {
        BASETEN_DECISION_PRICING
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(slug))
            .map(|&(_, input)| {
                ProviderModelPricing::usd_per_million(
                    input,
                    0.0,
                    u32::try_from(BASETEN_DECISION_CONTEXT).unwrap_or(u32::MAX),
                )
            })
    };
    crate::providers::live_catalog::current("baseten")
        .and_then(|catalog| catalog.decision_pricing(slug))
        .or_else(bundled)
}

fn inception_pricing(model: &str) -> Option<ProviderModelPricing> {
    match model {
        // Current launch card; no end date is published for the 50% promotion.
        "mercury-3" => Some(ProviderModelPricing {
            cache_read_cost: Some(0.01 / 1_000_000.0),
            ..ProviderModelPricing::usd_per_million(0.10, 0.35, 1_000_000)
        }),
        // Mercury 2.5 (2026-09-08) at its list price. A launch promotion bills
        // it 80% off ($0.04/$0.15) with no stated end date; the list price is
        // kept so a report never understates once the promotion lapses.
        "mercury-2.5" => Some(ProviderModelPricing::usd_per_million(0.20, 0.75, 260_000)),
        "mercury-2" => Some(ProviderModelPricing::usd_per_million(0.25, 0.75, 128_000)),
        // Mercury Coder is legacy (existing customers only) with a 128K window,
        // matching the registry; Mercury Edit 2 is the 32K FIM/edit model.
        "mercury-coder" => Some(ProviderModelPricing::usd_per_million(0.25, 0.75, 128_000)),
        "mercury-edit-2" => Some(ProviderModelPricing::usd_per_million(0.25, 0.75, 32_000)),
        _ => None,
    }
}

fn mistral_pricing(model: &str) -> Option<ProviderModelPricing> {
    match model {
        "mistral-large-4" | "mistral-large-4-0" => Some(ProviderModelPricing {
            cache_read_cost: Some(0.07 / 1_000_000.0),
            ..ProviderModelPricing::usd_per_million(0.70, 2.10, 1_000_000)
        }),
        "mistral-medium-3-5" | "mistral-medium-latest" => {
            Some(ProviderModelPricing::usd_per_million(1.50, 7.50, 262_144))
        }
        "mistral-large-2512" => Some(ProviderModelPricing::usd_per_million(0.50, 1.50, 262_144)),
        "mistral-small-2603" => Some(ProviderModelPricing::usd_per_million(0.15, 0.60, 262_144)),
        // The Ministral 3 family (GA 2025-12-02, vision): 14B, 8B and 3B.
        "ministral-14b-2512" => Some(ProviderModelPricing::usd_per_million(0.20, 0.20, 262_144)),
        "ministral-8b-2512" => Some(ProviderModelPricing::usd_per_million(0.15, 0.15, 262_144)),
        "ministral-3b-2512" => Some(ProviderModelPricing::usd_per_million(0.10, 0.10, 262_144)),
        "codestral-2508" => Some(ProviderModelPricing::usd_per_million(0.30, 0.90, 128_000)),
        // Retired by Mistral (Devstral 2 and Magistral Medium 1.2 on
        // 2026-07-31, Medium 3.1 on 2026-08-31). Kept so stored usage is priced.
        "devstral-2512" => Some(ProviderModelPricing::usd_per_million(0.40, 2.00, 262_144)),
        "mistral-medium-2508" => Some(ProviderModelPricing::usd_per_million(0.40, 2.00, 128_000)),
        "magistral-medium-2509" => Some(ProviderModelPricing::usd_per_million(2.00, 5.00, 128_000)),
        _ => None,
    }
}

fn google_pricing_at(model: &str, date: chrono::NaiveDate) -> Option<ProviderModelPricing> {
    let (input, output) = match model {
        "gemini-4-hydrogen" => (1.50, 7.50),
        // Standard tier, implicit caching only, no dated change listed
        // (https://aistudio.google.com/docs/pricing, read 2026-11-19).
        "gemini-4-neon" => (3.00, 15.00),
        "gemini-4-argon" | "gemini-4-carbon" => {
            if date < chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap() {
                (2.00, 10.00)
            } else {
                (4.00, 20.00)
            }
        }
        _ => return None,
    };
    Some(ProviderModelPricing {
        cache_read_cost: Some(input * 0.05 / 1_000_000.0),
        ..ProviderModelPricing::usd_per_million(input, output, 1_048_576)
    })
}

/// xAI bills a long-context tier once a prompt reaches 200K tokens (Grok
/// 4.5-4.7: $4/$12 instead of $2/$6). This table holds the short-context rate;
/// [`long_context_tier`] carries the long one ([`XAI_LONG_CONTEXT`]).
fn xai_pricing(model: &str) -> Option<ProviderModelPricing> {
    let (input, output, cache_read, context) = match model {
        // Grok 4.5 (2026-07-08), 4.6 (2026-08-12) and 4.7 (2026-09-21), the
        // latter xAI's current flagship: 500K context per docs.x.ai.
        "grok-4.7" | "grok-4.6" => (2.00, 6.00, 0.50, 500_000),
        "grok-4.5" => (2.00, 6.00, 0.30, 500_000),
        "grok-4.3" | "grok-4.3-latest" | "grok-latest" => (1.25, 2.50, 0.20, 1_000_000),
        "grok-4.20-0309-reasoning"
        | "grok-4.20-0309-non-reasoning"
        | "grok-4.20-multi-agent-0309" => (1.25, 2.50, 0.20, 1_000_000),
        "grok-build-0.1" => (1.00, 2.00, 0.20, 256_000),
        _ => return None,
    };
    Some(ProviderModelPricing {
        cache_read_cost: Some(cache_read / 1_000_000.0),
        ..ProviderModelPricing::usd_per_million(input, output, context)
    })
}

/// Estimated dollar cost of one completion, or `None` when the model's price is
/// unknown (local models, subscription providers, an unrecognised model id).
///
/// Priced by [`provider_model_pricing`] and nothing else: provider-specific
/// overrides first, then the canonical model catalog, except for the providers
/// [`blocks_fallback_pricing`] keeps off the catalog. Input and output only:
/// no cache buckets and no long-context tier. The per-reply dollar budget
/// (BR-35) prices with [`request_cost`] instead, which has both.
///
/// This used to fall back to the catalog on its own whenever
/// `provider_model_pricing` said `None`. For an unblocked provider that lookup
/// had already been made, so the fallback only ever fired for the blocked
/// ones, and there it priced exactly what the block exists to leave unpriced:
/// once the catalog gained `openai/gpt-6-sol`, a non-Claude Bedrock id
/// (`us.openai.gpt-6-sol`) got OpenAI's list price in the CLI cost line and
/// the budget while the usage report showed no cost for the same turn.
pub fn estimate_cost_usd(
    provider: &str,
    model: &str,
    input_tokens: u64,
    output_tokens: u64,
) -> Option<f64> {
    let pricing = provider_model_pricing(provider, model)?;
    Some(
        pricing.input_token_cost * input_tokens as f64
            + pricing.output_token_cost * output_tokens as f64,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::base::ModelInfo;

    #[test]
    fn november_openai_cache_rates_and_long_requests_use_the_new_rate_card() {
        for (id, input, output) in [
            ("gpt-6.2-astra", 8.0, 40.0),
            ("gpt-6.2-sol", 2.0, 10.0),
            ("gpt-6.1-sol", 2.0, 10.0),
            ("gpt-6.1-terra", 1.0, 5.0),
        ] {
            let pricing = provider_model_pricing("openai", id).unwrap();
            assert!(
                (pricing.input_token_cost * 1e6 - input).abs() < 1e-12,
                "{id}"
            );
            assert!(
                (pricing.output_token_cost * 1e6 - output).abs() < 1e-12,
                "{id}"
            );
            assert!(
                (pricing.cache_read_cost.unwrap() * 1e6 - input * 0.05).abs() < 1e-12,
                "{id}"
            );
            assert!(
                (pricing.cache_write_cost.unwrap() * 1e6 - input * 1.25).abs() < 1e-12,
                "{id}"
            );
            let short = request_cost("openai", id, &usage_of(100_000, 1_000, 10_000)).unwrap();
            let want = (100_000.0 * input + 1_000.0 * output + 10_000.0 * input * 0.05) / 1e6;
            assert!(!short.long_context, "{id}");
            assert!(!short.cache_excluded, "{id}");
            assert!((short.cost - want).abs() < 1e-12, "{id}: {}", short.cost);
            let long = request_cost("openai", id, &usage_of(250_000, 1_000, 50_000)).unwrap();
            let want =
                (250_000.0 * input * 2.0 + 1_000.0 * output * 1.5 + 50_000.0 * input * 0.1) / 1e6;
            assert!(long.long_context, "{id}");
            assert!((long.cost - want).abs() < 1e-12, "{id}: {}", long.cost);
        }
        let legacy = provider_model_pricing("openai", "gpt-6-sol").unwrap();
        assert!((legacy.cache_read_cost.unwrap() * 1e6 - 0.2).abs() < 1e-12);
        assert!(provider_model_pricing("codex", "gpt-6.2-astra").is_none());
    }

    #[test]
    fn november_fable_is_not_priced_as_fable_5_1() {
        let pricing = provider_model_pricing("anthropic", "claude-fable-5-2").unwrap();
        assert!((pricing.input_token_cost * 1e6 - 8.0).abs() < 1e-12);
        assert!((pricing.output_token_cost * 1e6 - 40.0).abs() < 1e-12);
        assert!((pricing.cache_read_cost.unwrap() * 1e6 - 0.2).abs() < 1e-12);
        assert!((pricing.cache_write_cost.unwrap() * 1e6 - 10.0).abs() < 1e-12);
        let old = provider_model_pricing("anthropic", "claude-fable-5-1").unwrap();
        assert!((old.input_token_cost * 1e6 - 10.0).abs() < 1e-12);
        assert!(provider_model_pricing("claude_code", "claude-fable-5-2").is_none());
    }

    #[test]
    fn november_new_direct_models_include_their_own_cache_rates() {
        for (provider, id, input, output, cache) in [
            ("moonshot", "kimi-k3.1-pro", 2.0, 10.0, 0.2),
            ("moonshot", "kimi-k3.1-pro-highspeed", 4.0, 20.0, 0.2),
            ("inception", "mercury-3", 0.1, 0.35, 0.01),
            ("mistral", "mistral-large-4", 0.7, 2.1, 0.07),
            ("google", "gemini-4-hydrogen", 1.5, 7.5, 0.075),
        ] {
            let cost = request_cost(provider, id, &usage_of(50_000, 1_000, 10_000)).unwrap();
            let want = (50_000.0 * input + 1_000.0 * output + 10_000.0 * cache) / 1e6;
            assert!(!cost.cache_excluded, "{provider}/{id}");
            assert!(
                (cost.cost - want).abs() < 1e-12,
                "{provider}/{id}: {}",
                cost.cost
            );
        }
    }

    #[test]
    fn november_xai_cache_and_older_long_context_cards_are_not_dropped() {
        for (id, input, output, cache) in [
            ("grok-4.7", 2.0, 6.0, 0.5),
            ("grok-4.5", 2.0, 6.0, 0.3),
            ("grok-4.3", 1.25, 2.5, 0.2),
            ("grok-build-0.1", 1.0, 2.0, 0.2),
        ] {
            let short = request_cost("xai", id, &usage_of(100_000, 1_000, 10_000)).unwrap();
            let want = (100_000.0 * input + 1_000.0 * output + 10_000.0 * cache) / 1e6;
            assert!(!short.cache_excluded, "{id}");
            assert!((short.cost - want).abs() < 1e-12, "{id}: {}", short.cost);
            let long = request_cost("xai", id, &usage_of(250_000, 1_000, 10_000)).unwrap();
            let want = (250_000.0 * input + 1_000.0 * output + 10_000.0 * cache) * 2.0 / 1e6;
            assert!(long.long_context, "{id}");
            assert!((long.cost - want).abs() < 1e-12, "{id}: {}", long.cost);
            assert!(
                !request_cost("xai", id, &usage_of(189_999, 1_000, 10_000))
                    .unwrap()
                    .long_context,
                "{id}"
            );
            assert!(
                request_cost("xai", id, &usage_of(190_000, 1_000, 10_000))
                    .unwrap()
                    .long_context,
                "{id}"
            );
        }
    }

    #[test]
    fn november_azure_capability_mapping_does_not_invent_new_retail_prices() {
        for id in [
            "gpt-6.2-sol-2026-11-17",
            "gpt-6.2-astra-2026-11-17",
            "gpt-6.1-sol-2026-09-29",
            "gpt-6.1-terra-2026-10-26",
        ] {
            assert!(provider_model_pricing("azure_openai", id).is_none(), "{id}");
            assert!(
                resolve_pricing_with_metadata("azure_openai", id, None).is_none(),
                "{id}"
            );
        }
        let id = "gpt-6.2-sol-2026-11-17";
        let metadata = ProviderMetadata::with_models(
            "azure_openai",
            "Azure",
            "test",
            id,
            vec![ModelInfo::with_cost(id, 1_050_000, 3e-6, 15e-6)],
            "",
            vec![],
        );
        let verified = resolve_pricing_with_metadata("azure_openai", id, Some(&metadata)).unwrap();
        assert_eq!(verified.input_token_cost, 3e-6);
        assert_eq!(verified.output_token_cost, 15e-6);
        assert_eq!(verified.cache_read_cost, None);
        assert_eq!(verified.cache_write_cost, None);
        assert_eq!(long_context_tier("azure_openai", id), None);
    }

    #[test]
    fn november_google_promotion_changes_only_its_direct_scheduled_card() {
        let before = chrono::NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        let after = chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        for id in ["gemini-4-argon", "gemini-4-carbon"] {
            let launch = google_pricing_at(id, before).unwrap();
            let standard = google_pricing_at(id, after).unwrap();
            assert_eq!(launch.input_token_cost, 2e-6);
            assert_eq!(launch.output_token_cost, 10e-6);
            assert!((launch.cache_read_cost.unwrap() - 0.1e-6).abs() < 1e-15);
            assert_eq!(standard.input_token_cost, 4e-6);
            assert_eq!(standard.output_token_cost, 20e-6);
            assert!((standard.cache_read_cost.unwrap() - 0.2e-6).abs() < 1e-15);
            assert_eq!(standard.cache_write_cost, None);
        }
        assert_eq!(
            google_pricing_at("gemini-4-hydrogen", before),
            google_pricing_at("gemini-4-hydrogen", after)
        );
    }

    #[test]
    fn november_hosted_prices_remain_unknown_without_the_hosts_rate() {
        for (provider, id) in [
            ("versa_azure", "gpt-6.2-sol-2026-11-17"),
            ("gcp_vertex_ai", "gemini-4-hydrogen"),
            ("gcp_vertex_ai", "claude-sonnet-5-5"),
            ("databricks", "databricks-gpt-6-1-sol"),
            ("databricks", "databricks-claude-sonnet-5-5"),
            ("databricks", "databricks-gemini-4-argon"),
            ("tetrate", "gpt-6.2-sol"),
            ("aws_bedrock", "us.anthropic.claude-fable-5-2"),
            ("versa_bedrock", "us.anthropic.claude-fable-5-2"),
        ] {
            assert!(
                provider_model_pricing(provider, id).is_none(),
                "{provider}/{id}"
            );
            assert!(
                resolve_pricing_with_metadata(provider, id, None).is_none(),
                "{provider}/{id}"
            );
        }
    }

    #[test]
    fn november_direct_and_openrouter_kimi_cards_stay_distinct() {
        let direct = provider_model_pricing("moonshot", "kimi-k3.1-pro").unwrap();
        let highspeed = provider_model_pricing("moonshot", "kimi-k3.1-pro-highspeed").unwrap();
        let route = provider_model_pricing("openrouter", "moonshotai/kimi-k3.1-pro").unwrap();
        assert_eq!(direct.context_length, Some(1_000_000));
        assert_eq!(direct.input_token_cost, 2e-6);
        assert_eq!(direct.cache_write_cost, Some(2e-6));
        assert_eq!(highspeed.input_token_cost, 4e-6);
        assert_eq!(highspeed.cache_write_cost, Some(4e-6));
        assert_eq!(route.context_length, Some(1_048_576));
        assert!((route.input_token_cost - 0.2403e-6).abs() < 1e-15);
        assert!((route.output_token_cost - 8.4023e-6).abs() < 1e-15);
        assert!((route.cache_read_cost.unwrap() - 0.2e-6).abs() < 1e-15);
        assert_eq!(route.cache_write_cost, None);
    }

    #[test]
    fn november_baseten_k31_uses_its_own_host_card_and_exact_context() {
        let id = "moonshotai/Kimi-K3.1-Pro";
        let pricing = provider_model_pricing("baseten", id).unwrap();
        assert_eq!(pricing.context_length, Some(1_048_576));
        assert_eq!(pricing.input_token_cost, 2e-6);
        assert_eq!(pricing.output_token_cost, 10e-6);
        assert!((pricing.cache_read_cost.unwrap() - 0.2e-6).abs() < 1e-15);
        assert_eq!(pricing.cache_write_cost, None);
        let cost = request_cost("baseten", id, &usage_of(50_000, 1_000, 10_000)).unwrap();
        assert!(!cost.cache_excluded);
        assert!((cost.cost - 0.112).abs() < 1e-12);
        assert!(maybe_get_canonical_model("baseten", id).is_none());
        let legacy = provider_model_pricing("baseten", "moonshotai/Kimi-K3").unwrap();
        assert_eq!(legacy.context_length, Some(1_048_576));
        assert_eq!(legacy.input_token_cost, 3e-6);
        assert_eq!(legacy.output_token_cost, 15e-6);
    }

    #[test]
    fn estimate_cost_prices_a_provider_override() {
        // groq/llama-3.1-8b-instant: $0.05/M in, $0.08/M out.
        let cost = estimate_cost_usd("groq", "llama-3.1-8b-instant", 1_000_000, 1_000_000).unwrap();
        assert!((cost - 0.13).abs() < 1e-9, "expected $0.13, got {cost}");
    }

    #[test]
    fn estimate_cost_is_none_for_an_unknown_model() {
        assert!(estimate_cost_usd("ollama", "llama3", 1_000, 1_000).is_none());
        assert!(estimate_cost_usd("nope", "not-a-model", 1_000, 1_000).is_none());
    }

    #[test]
    fn estimate_cost_never_prices_what_the_shared_resolver_leaves_unpriced() {
        // A non-Claude model on Bedrock is unpriced (blocks_fallback_pricing),
        // but the catalog does hold its first-party record: `us.openai.gpt-6-sol`
        // maps to openai/gpt-6-sol. The CLI cost line and the BR-35 budget must
        // agree with the usage report and leave it unpriced too.
        for (provider, model) in [
            ("bedrock", "us.openai.gpt-6-sol"),
            ("aws_bedrock", "us.openai.gpt-5.6-terra"),
        ] {
            assert!(
                crate::providers::canonical::maybe_get_canonical_model(provider, model).is_some(),
                "{provider}/{model}: the catalog must hold a record, or this proves nothing"
            );
            assert!(provider_model_pricing(provider, model).is_none());
            assert!(
                estimate_cost_usd(provider, model, 1_000_000, 1_000_000).is_none(),
                "{provider}/{model} must not be given an estimated cost"
            );
        }
        // And where the resolver does price, the estimate is its figure: Opus
        // 5.5 at $4 in + $20 out per MTok.
        let cost = estimate_cost_usd("anthropic", "claude-opus-5-5", 1_000_000, 1_000_000).unwrap();
        assert!((cost - 24.0).abs() < 1e-9, "got {cost}");
    }

    #[test]
    fn openrouter_uses_openrouter_specific_price() {
        let pricing = provider_model_pricing("openrouter", "deepseek/deepseek-v4-flash").unwrap();
        assert_eq!(pricing.input_token_cost, 0.09 / 1_000_000.0);
        assert_eq!(pricing.output_token_cost, 0.18 / 1_000_000.0);
        assert_eq!(pricing.context_length, Some(1_048_576));
    }

    #[test]
    fn direct_zai_uses_zai_price() {
        let pricing = provider_model_pricing("zai", "glm-5.2").unwrap();
        assert_eq!(pricing.input_token_cost, 1.40 / 1_000_000.0);
        assert_eq!(pricing.output_token_cost, 4.40 / 1_000_000.0);
    }

    #[test]
    fn canonical_models_are_resolved_through_the_shared_pricing_function() {
        let pricing = provider_model_pricing("openai", "gpt-4o").unwrap();
        assert_eq!(pricing.input_token_cost, 2.50 / 1_000_000.0);
        assert_eq!(pricing.output_token_cost, 10.00 / 1_000_000.0);
        assert_eq!(pricing.cache_read_cost, None);
        assert_eq!(pricing.cache_write_cost, None);
    }

    /// `(provider, model)` → `($/MTok in, $/MTok out, context)`.
    fn assert_priced(provider: &str, model: &str, (input, output, context): (f64, f64, u32)) {
        let p = provider_model_pricing(provider, model)
            .unwrap_or_else(|| panic!("{provider}/{model} must be priced"));
        assert!(
            (p.input_token_cost - input / 1_000_000.0).abs() < 1e-15,
            "{provider}/{model} input {}",
            p.input_token_cost
        );
        assert!(
            (p.output_token_cost - output / 1_000_000.0).abs() < 1e-15,
            "{provider}/{model} output {}",
            p.output_token_cost
        );
        assert_eq!(
            p.context_length,
            Some(context),
            "{provider}/{model} context"
        );
    }

    #[test]
    fn openais_current_lineup_is_priced_through_the_canonical_catalog() {
        // OpenAI and Azure have no explicit table here; they price through
        // canonical_models.json. Until 2026-09-25 the catalog had no GPT-5.6
        // or GPT-6 record, so OpenAI's own default model showed no cost. The
        // Azure ids are deployment-style (`<model>-<version date>`) and must
        // resolve to the same records.
        for (provider, model, want) in [
            ("openai", "gpt-6-astra", (10.0, 50.0, 1_050_000)),
            ("openai", "gpt-6-sol", (2.0, 10.0, 1_050_000)),
            ("openai", "gpt-6-luna", (0.10, 0.50, 1_050_000)),
            ("openai", "gpt-5.6", (4.0, 20.0, 1_050_000)),
            ("openai", "gpt-5.6-sol", (4.0, 20.0, 1_050_000)),
            ("openai", "gpt-5.6-terra", (2.0, 12.0, 1_050_000)),
            ("openai", "gpt-5.6-luna", (0.20, 1.20, 1_050_000)),
            (
                "azure_openai",
                "gpt-6-sol-2026-09-22",
                (2.0, 10.0, 1_050_000),
            ),
            (
                "azure_openai",
                "gpt-6-astra-2026-09-03",
                (10.0, 50.0, 1_050_000),
            ),
            (
                "azure_openai",
                "gpt-6-luna-2026-09-22",
                (0.10, 0.50, 1_050_000),
            ),
            (
                "azure_openai",
                "gpt-5.6-terra-2026-07-09",
                (2.0, 12.0, 1_050_000),
            ),
            (
                "versa_azure",
                "gpt-6-sol-2026-09-22",
                (2.0, 10.0, 1_050_000),
            ),
        ] {
            assert_priced(provider, model, want);
        }
    }

    #[test]
    fn new_hosted_models_are_priced_through_the_canonical_catalog() {
        // Gemini and the OpenRouter slugs with no explicit row fall through to
        // the catalog, which carries the vendor's list price.
        for (provider, model, want) in [
            ("google", "gemini-3.8-flash", (0.75, 3.75, 1_048_576)),
            ("google", "gemini-3.7-flash", (0.75, 3.75, 1_048_576)),
            ("google", "gemini-3.6-flash", (0.75, 3.75, 1_048_576)),
            ("google", "gemini-3.5-flash-lite", (0.30, 2.50, 1_048_576)),
            ("gcp_vertex_ai", "gemini-3.8-flash", (0.75, 3.75, 1_048_576)),
            ("openrouter", "openai/gpt-6-sol", (2.0, 10.0, 1_050_000)),
            (
                "openrouter",
                "anthropic/claude-opus-5.5",
                (4.0, 20.0, 1_000_000),
            ),
            (
                "openrouter",
                "anthropic/claude-fable-5.1",
                (10.0, 50.0, 1_000_000),
            ),
            (
                "openrouter",
                "google/gemini-3.8-flash",
                (0.75, 3.75, 1_048_576),
            ),
            ("openrouter", "x-ai/grok-4.7", (2.0, 6.0, 500_000)),
            ("openrouter", "moonshotai/kimi-k3", (3.0, 15.0, 1_048_576)),
            ("openrouter", "z-ai/glm-5.3", (1.40, 4.40, 1_048_576)),
            (
                "openrouter",
                "deepseek/deepseek-v4.1-flash",
                (0.15, 0.60, 1_048_576),
            ),
        ] {
            assert_priced(provider, model, want);
        }
    }

    #[test]
    fn direct_provider_tables_price_the_september_2026_models() {
        for (provider, model, want) in [
            ("xai", "grok-4.7", (2.00, 6.00, 500_000)),
            ("xai", "grok-4.6", (2.00, 6.00, 500_000)),
            ("xai", "grok-4.5", (2.00, 6.00, 500_000)),
            ("custom_deepseek", "deepseek-flash", (0.15, 0.60, 1_000_000)),
            (
                "custom_deepseek",
                "deepseek-v4-pro",
                (0.66, 1.98, 1_000_000),
            ),
            ("groq", "qwen/qwen3.8-27b", (0.80, 4.00, 131_072)),
            ("mistral", "ministral-14b-2512", (0.20, 0.20, 262_144)),
            ("mistral", "ministral-3b-2512", (0.10, 0.10, 262_144)),
            ("inception", "mercury-2.5", (0.20, 0.75, 260_000)),
            ("zai", "glm-5.3", (1.40, 4.40, 1_048_576)),
            ("zai", "glm-5.3-flash", (0.15, 0.50, 1_048_576)),
            ("zai", "glm-5.3-flashx", (0.37, 1.25, 1_048_576)),
            ("xiaomi_mimo", "mimo-v2.6-flash", (0.14, 0.28, 1_048_576)),
            ("xiaomi_mimo", "mimo-v2.6-pro", (0.435, 0.87, 1_048_576)),
        ] {
            assert_priced(provider, model, want);
        }
    }

    #[test]
    fn deepseeks_retired_names_bill_at_the_flash_rate() {
        // DeepSeek routes the retired V4-Flash name to V4.1-Flash and bills it
        // at Flash's rate; the discontinued chat/reasoner aliases keep a price
        // only so stored usage rows are not dropped from a report.
        let flash = provider_model_pricing("deepseek", "deepseek-flash").unwrap();
        for retired in ["deepseek-v4-flash", "deepseek-chat", "deepseek-reasoner"] {
            assert_eq!(
                provider_model_pricing("deepseek", retired).as_ref(),
                Some(&flash),
                "{retired}"
            );
        }
    }

    #[test]
    fn retired_models_stay_priced_for_stored_usage() {
        // Usage rows record the model they ran on, and a report prices them
        // when it is read. A model the vendor retired must keep its row, or
        // every past turn on it silently falls out of the total.
        for (provider, model) in [
            ("moonshot", "kimi-k2.5"),
            ("mistral", "devstral-2512"),
            ("mistral", "magistral-medium-2509"),
            ("mistral", "mistral-medium-2508"),
            ("xiaomi_mimo", "mimo-v2.5"),
            ("xiaomi_mimo", "mimo-v2.5-pro"),
            ("inception", "mercury-coder"),
            ("groq", "llama-3.3-70b-versatile"),
        ] {
            assert!(
                provider_model_pricing(provider, model).is_some(),
                "{provider}/{model} must stay priced"
            );
        }
    }

    #[test]
    fn direct_moonshot_uses_direct_platform_prices_for_all_shipped_models() {
        // The sync path (CLI cost line, /config/pricing, BR-35 budget) must
        // serve the direct-platform rates for every Moonshot model — the
        // ones moonshot.json lists and the discontinued k2.5 that stored
        // usage rows still name — never fall through to the OpenRouter-derived
        // canonical record.
        for (model, want_in, want_out, want_ctx) in [
            ("kimi-k3", 3.00, 15.00, 1_048_576),
            ("kimi-k2.7-code-highspeed", 1.90, 8.00, 262_144),
            ("kimi-k2.7-code", 0.95, 4.00, 262_144),
            ("kimi-k2.6", 0.95, 4.00, 262_144),
            ("kimi-k2.5", 0.60, 3.00, 262_144),
        ] {
            let p = provider_model_pricing("moonshot", model).unwrap();
            assert_eq!(p.input_token_cost, want_in / 1_000_000.0, "{model}");
            assert_eq!(p.output_token_cost, want_out / 1_000_000.0, "{model}");
            assert_eq!(p.context_length, Some(want_ctx), "{model}");
        }
        // OpenRouter keeps its own (hosted) rates for the same models. The
        // two are separate price sheets that happen to agree on k2.6 today
        // and disagree on k2.7-code.
        let hosted = provider_model_pricing("openrouter", "moonshotai/kimi-k2.6").unwrap();
        assert_eq!(hosted.input_token_cost, 0.95 / 1_000_000.0);
        assert_eq!(hosted.output_token_cost, 4.00 / 1_000_000.0);
        let hosted = provider_model_pricing("openrouter", "moonshotai/kimi-k2.7-code").unwrap();
        assert_eq!(hosted.input_token_cost, 0.6562 / 1_000_000.0);
        assert_eq!(hosted.output_token_cost, 3.30 / 1_000_000.0);
    }

    /// Both paths price a Baseten model's cached input, whatever casing the
    /// session stored the slug in. The async path reads baseten.json, which
    /// has no cache field; without the merge every cached token would be
    /// left out of the cost (`cache_excluded`), understating it.
    #[tokio::test]
    async fn baseten_prices_cached_input_on_both_paths() {
        let sync = provider_model_pricing("baseten", "zai-org/GLM-5.3").unwrap();
        let resolved = resolved_provider_model_pricing("baseten", "zai-org/GLM-5.3")
            .await
            .unwrap();
        for pricing in [&sync, &resolved] {
            assert!((pricing.input_token_cost - 1.40e-6).abs() < 1e-15);
            assert!((pricing.output_token_cost - 4.40e-6).abs() < 1e-15);
            assert!((pricing.cache_read_cost.unwrap() - 0.14e-6).abs() < 1e-15);
            assert_eq!(pricing.cache_write_cost, None);

            let turn = cost_with_pricing(pricing, 1_000_000, 0, 1_000_000, 0);
            assert!(!turn.cache_excluded);
            assert!((turn.cost - 1.54).abs() < 1e-9, "{}", turn.cost);
        }
    }

    /// A table that disagrees with the JSON on rates lends it no cache rate.
    #[test]
    fn cache_rates_are_not_borrowed_across_different_prices() {
        let json = ProviderModelPricing::usd_per_million(1.00, 2.00, 1_000);
        let table = ProviderModelPricing {
            cache_read_cost: Some(0.1e-6),
            ..ProviderModelPricing::usd_per_million(1.50, 2.00, 1_000)
        };
        assert_eq!(with_cache_rates_from(json.clone(), Some(&table)), json);
    }

    #[test]
    fn a_moonshot_model_is_priced_by_exactly_one_table() {
        // moonshot_pricing chains the two tables and takes the first hit, so a
        // name in both would silently let the guarded row shadow the other.
        for &(name, _, _, _) in MOONSHOT_UNLISTED_PRICING {
            assert!(
                !MOONSHOT_SYNC_PRICING.iter().any(|(n, _, _, _)| *n == name),
                "{name} is in both Moonshot pricing tables"
            );
        }
    }

    #[test]
    fn kimi_k2_5_canonical_record_prices_hosted_access() {
        // k2.5 has no OpenRouter-specific override, so this exercises the
        // canonical registry record end-to-end via the fallback path — the
        // record any hosting provider's usage attribution resolves through.
        let p = provider_model_pricing("openrouter", "moonshotai/kimi-k2.5").unwrap();
        assert!((p.input_token_cost - 0.60 / 1_000_000.0).abs() < 1e-15);
        assert!((p.output_token_cost - 3.00 / 1_000_000.0).abs() < 1e-15);
        assert_eq!(p.context_length, Some(262_144));
    }

    #[test]
    fn async_resolution_prefers_declarative_metadata_over_sync_override() {
        // The async path treats provider metadata (declarative JSON, e.g.
        // moonshot.json) as authoritative: when the metadata prices a model,
        // that pricing wins even though the sync table also carries an
        // explicit entry for the same (provider, model).
        let metadata = ProviderMetadata::with_models(
            "moonshot",
            "Moonshot AI (Kimi)",
            "test",
            "kimi-k2.6",
            vec![ModelInfo::with_cost(
                "kimi-k2.6",
                262_144,
                0.000_001,
                0.000_005,
            )],
            "",
            vec![],
        );
        let p = resolve_pricing_with_metadata("moonshot", "kimi-k2.6", Some(&metadata)).unwrap();
        assert_eq!(
            p.input_token_cost, 0.000_001,
            "metadata outranks sync table"
        );
        assert_eq!(p.output_token_cost, 0.000_005);

        // Without metadata the explicit sync table is the fallback…
        let p = resolve_pricing_with_metadata("moonshot", "kimi-k2.6", None).unwrap();
        assert_eq!(p.input_token_cost, 0.95 / 1_000_000.0);
        assert_eq!(p.output_token_cost, 4.00 / 1_000_000.0);
        // …including for a model the metadata does not price.
        let p = resolve_pricing_with_metadata("moonshot", "kimi-k2.5", Some(&metadata)).unwrap();
        assert_eq!(p.input_token_cost, 0.60 / 1_000_000.0);
    }

    #[test]
    fn blocked_provider_ignores_metadata_pricing_on_the_async_path() {
        // Providers in blocks_fallback_pricing (Anthropic & co) stay
        // hardcoded-only: metadata must not price an unknown tier, and the
        // explicit table keeps serving the known ones. `claude-opus-9` is a
        // made-up version of a real family, the shape a guess would latch on to.
        let metadata = ProviderMetadata::with_models(
            "anthropic",
            "Anthropic",
            "test",
            "claude-opus-9",
            vec![ModelInfo::with_cost(
                "claude-opus-9",
                200_000,
                0.000_001,
                0.000_005,
            )],
            "",
            vec![],
        );
        assert!(
            resolve_pricing_with_metadata("anthropic", "claude-opus-9", Some(&metadata)).is_none()
        );
        let p =
            resolve_pricing_with_metadata("anthropic", "claude-opus-5", Some(&metadata)).unwrap();
        assert_eq!(p.input_token_cost, 5.0 / 1_000_000.0);
    }

    #[test]
    fn declarative_provider_metadata_resolves_configured_prices() {
        let metadata = ProviderMetadata::with_models(
            "custom_acme",
            "Acme",
            "test",
            "acme-model",
            vec![ModelInfo::with_cost(
                "acme-model",
                32_000,
                0.000_002,
                0.000_008,
            )],
            "",
            vec![],
        );
        let pricing = pricing_from_provider_metadata(&metadata, "acme-model").unwrap();
        assert_eq!(pricing.input_token_cost, 0.000_002);
        assert_eq!(pricing.output_token_cost, 0.000_008);
        assert_eq!(pricing.context_length, Some(32_000));
    }

    #[test]
    fn local_or_subscription_models_are_unpriced() {
        assert!(provider_model_pricing("ollama", "llama3").is_none());
        assert!(provider_model_pricing("github_copilot", "gpt-5.5").is_none());
    }

    #[test]
    fn model_cost_multiplies_tokens_by_per_token_rate() {
        // glm-5.2 on zai: $1.40 / 1M input, $4.40 / 1M output.
        // Hand-computed for 2,000,000 input + 500,000 output tokens:
        //   input:  2_000_000 * 1.40 / 1_000_000 = 2.80
        //   output:   500_000 * 4.40 / 1_000_000 = 2.20
        //   total = 5.00
        let cost = model_cost("zai", "glm-5.2", 2_000_000, 500_000).unwrap();
        assert!((cost - 5.00).abs() < 1e-9, "got {cost}");
    }

    #[test]
    fn model_cost_is_none_for_unpriced_pair() {
        assert!(model_cost("ollama", "llama3", 1_000, 1_000).is_none());
    }

    #[test]
    fn model_cost_of_zero_tokens_is_zero_not_none_for_priced_model() {
        assert_eq!(model_cost("zai", "glm-5.2", 0, 0), Some(0.0));
    }

    #[test]
    fn claude_sonnet_priced_natively_and_on_bedrock() {
        // Sonnet: $3/M input, $15/M output; cache read 0.1x = $0.30/M,
        // cache write 1.25x = $3.75/M.
        for (provider, model) in [
            ("anthropic", "claude-sonnet-4-20250514"),
            ("bedrock", "us.anthropic.claude-sonnet-4-20250514-v1:0"),
        ] {
            let p = provider_model_pricing(provider, model).unwrap();
            assert_eq!(p.input_token_cost, 3.0 / 1_000_000.0);
            assert_eq!(p.output_token_cost, 15.0 / 1_000_000.0);
            // Cache read = 0.1x input, write = 1.25x input (float-tolerant).
            assert!((p.cache_read_cost.unwrap() - 0.30 / 1_000_000.0).abs() < 1e-15);
            assert!((p.cache_write_cost.unwrap() - 3.75 / 1_000_000.0).abs() < 1e-15);
        }
    }

    /// Asserts one Claude id's full price record: $/MTok in and out, context,
    /// and the cache read / write rates in $/MTok.
    fn assert_claude_price(
        provider: &str,
        model: &str,
        (input, output, context, cache_read, cache_write): (f64, f64, u32, f64, f64),
    ) {
        let p = provider_model_pricing(provider, model)
            .unwrap_or_else(|| panic!("{provider}/{model} must be priced"));
        let per_token = |usd_per_mtok: f64| usd_per_mtok / 1_000_000.0;
        let close = |got: f64, want: f64| (got - per_token(want)).abs() < 1e-15;
        assert!(close(p.input_token_cost, input), "{provider}/{model} input");
        assert!(
            close(p.output_token_cost, output),
            "{provider}/{model} output"
        );
        assert_eq!(
            p.context_length,
            Some(context),
            "{provider}/{model} context"
        );
        assert!(
            close(p.cache_read_cost.unwrap(), cache_read),
            "{provider}/{model} cache read {:?}",
            p.cache_read_cost
        );
        assert!(
            close(p.cache_write_cost.unwrap(), cache_write),
            "{provider}/{model} cache write {:?}",
            p.cache_write_cost
        );
    }

    #[test]
    fn every_claude_tier_bills_anthropics_published_rate() {
        // Anthropic's pricing page, 2026-09-25: (in, out, context, cache hit,
        // 5-minute cache write), all $/MTok. One row per tier, native id.
        for (model, want) in [
            ("claude-fable-5-1", (10.0, 50.0, 1_000_000, 0.25, 12.50)),
            ("claude-mythos-5-1", (10.0, 50.0, 1_000_000, 0.25, 12.50)),
            ("claude-fable-5", (10.0, 50.0, 1_000_000, 1.00, 12.50)),
            ("claude-mythos-5", (10.0, 50.0, 1_000_000, 1.00, 12.50)),
            ("claude-opus-5-5", (4.0, 20.0, 1_000_000, 0.20, 5.00)),
            ("claude-opus-5", (5.0, 25.0, 1_000_000, 0.50, 6.25)),
            ("claude-opus-4-8", (5.0, 25.0, 1_000_000, 0.50, 6.25)),
            ("claude-opus-4-7", (5.0, 25.0, 1_000_000, 0.50, 6.25)),
            ("claude-opus-4-6", (5.0, 25.0, 1_000_000, 0.50, 6.25)),
            ("claude-opus-4-5-20251101", (5.0, 25.0, 200_000, 0.50, 6.25)),
            (
                "claude-opus-4-1-20250805",
                (15.0, 75.0, 200_000, 1.50, 18.75),
            ),
            ("claude-opus-4-20250514", (15.0, 75.0, 200_000, 1.50, 18.75)),
            ("claude-opus-4-0", (15.0, 75.0, 200_000, 1.50, 18.75)),
            ("claude-3-opus-20240229", (15.0, 75.0, 200_000, 1.50, 18.75)),
            ("claude-sonnet-5-5", (2.0, 10.0, 1_000_000, 0.10, 2.50)),
            ("claude-sonnet-5", (2.0, 10.0, 1_000_000, 0.20, 2.50)),
            ("claude-sonnet-4-6", (3.0, 15.0, 1_000_000, 0.30, 3.75)),
            (
                "claude-sonnet-4-5-20250929",
                (3.0, 15.0, 200_000, 0.30, 3.75),
            ),
            ("claude-sonnet-4-20250514", (3.0, 15.0, 200_000, 0.30, 3.75)),
            (
                "claude-3-7-sonnet-20250219",
                (3.0, 15.0, 200_000, 0.30, 3.75),
            ),
            // Haiku 5.5's short card (a prompt of 100K tokens or fewer).
            ("claude-haiku-5-5", (0.10, 0.50, 1_000_000, 0.01, 0.125)),
            ("claude-haiku-4-5-20251001", (1.0, 5.0, 200_000, 0.10, 1.25)),
            (
                "claude-3-5-haiku-20241022",
                (0.80, 4.0, 200_000, 0.08, 1.00),
            ),
            (
                "claude-3-haiku-20240307",
                (0.25, 1.25, 200_000, 0.025, 0.3125),
            ),
        ] {
            assert_claude_price("anthropic", model, want);
        }
    }

    #[test]
    fn bedrock_claude_ids_bill_the_first_party_rate() {
        // Bedrock ids carry a region/`anthropic.` prefix and, before Opus 4.7,
        // a `-v1:0` / `-v1` suffix. The 10% regional-endpoint premium is not
        // modelled, so the `us.` profiles price exactly like the native ids.
        for (model, want) in [
            (
                "us.anthropic.claude-opus-5-5",
                (4.0, 20.0, 1_000_000, 0.20, 5.00),
            ),
            (
                "anthropic.claude-opus-5-5",
                (4.0, 20.0, 1_000_000, 0.20, 5.00),
            ),
            (
                "us.anthropic.claude-fable-5-1",
                (10.0, 50.0, 1_000_000, 0.25, 12.50),
            ),
            (
                "us.anthropic.claude-opus-5",
                (5.0, 25.0, 1_000_000, 0.50, 6.25),
            ),
            (
                "us.anthropic.claude-opus-5-v1:0",
                (5.0, 25.0, 1_000_000, 0.50, 6.25),
            ),
            (
                "us.anthropic.claude-opus-4-8",
                (5.0, 25.0, 1_000_000, 0.50, 6.25),
            ),
            (
                "us.anthropic.claude-opus-4-6-v1",
                (5.0, 25.0, 1_000_000, 0.50, 6.25),
            ),
            (
                "us.anthropic.claude-opus-4-5-20251101-v1:0",
                (5.0, 25.0, 200_000, 0.50, 6.25),
            ),
            (
                "anthropic.claude-opus-4-20250514-v1:0",
                (15.0, 75.0, 200_000, 1.50, 18.75),
            ),
            (
                "us.anthropic.claude-sonnet-5-5",
                (2.0, 10.0, 1_000_000, 0.10, 2.50),
            ),
            (
                "us.anthropic.claude-sonnet-5",
                (2.0, 10.0, 1_000_000, 0.20, 2.50),
            ),
            (
                "us.anthropic.claude-sonnet-4-6",
                (3.0, 15.0, 1_000_000, 0.30, 3.75),
            ),
            (
                "us.anthropic.claude-haiku-5-5",
                (0.10, 0.50, 1_000_000, 0.01, 0.125),
            ),
            (
                "us.anthropic.claude-haiku-4-5-20251001-v1:0",
                (1.0, 5.0, 200_000, 0.10, 1.25),
            ),
            (
                "anthropic.claude-3-5-haiku-20241022-v1:0",
                (0.80, 4.0, 200_000, 0.08, 1.00),
            ),
        ] {
            assert_claude_price("bedrock", model, want);
        }
    }

    #[test]
    fn a_claude_version_inside_a_longer_one_does_not_match_it() {
        // The substring traps that priced this table wrong until 2026-09-25:
        // "opus-5" is inside "opus-5-5", "fable-5" inside "fable-5-1" and
        // "mythos-5" inside "mythos-5-1". Each longer id must get its own
        // rate, never its prefix's.
        let opus_5_5 = provider_model_pricing("anthropic", "claude-opus-5-5").unwrap();
        let opus_5 = provider_model_pricing("anthropic", "claude-opus-5").unwrap();
        assert_ne!(opus_5_5.input_token_cost, opus_5.input_token_cost);
        for (longer, shorter) in [
            ("claude-fable-5-1", "claude-fable-5"),
            ("claude-mythos-5-1", "claude-mythos-5"),
        ] {
            let longer = provider_model_pricing("anthropic", longer).unwrap();
            let shorter = provider_model_pricing("anthropic", shorter).unwrap();
            assert_ne!(longer.cache_read_cost, shorter.cache_read_cost);
        }
        // And the reverse: 4.5-generation ids do not contain the 5.x names
        // ("opus-4-5" is not "opus-5", "sonnet-4-5" is not "sonnet-5").
        let opus_4_5 = provider_model_pricing("anthropic", "claude-opus-4-5").unwrap();
        assert_eq!(opus_4_5.context_length, Some(200_000));
        let sonnet_4_5 = provider_model_pricing("anthropic", "claude-sonnet-4-5").unwrap();
        assert_eq!(sonnet_4_5.input_token_cost, 3.0 / 1_000_000.0);
        // A snapshot date is not a minor version: 20250514 must not read as
        // Opus 4.2 or Sonnet 4.2.
        let sonnet_4 = provider_model_pricing("anthropic", "claude-sonnet-4-20250514").unwrap();
        assert_eq!(sonnet_4.context_length, Some(200_000));
    }

    #[test]
    fn dotted_claude_spellings_price_like_the_dashed_ids() {
        // GitHub Copilot and OpenRouter spell versions with a dot. Same model,
        // same price.
        for (dotted, dashed) in [
            ("claude-opus-5.5", "claude-opus-5-5"),
            ("claude-fable-5.1", "claude-fable-5-1"),
            ("claude-opus-4.8", "claude-opus-4-8"),
            ("claude-opus-4.5", "claude-opus-4-5"),
            ("claude-sonnet-4.6", "claude-sonnet-4-6"),
            ("claude-haiku-4.5", "claude-haiku-4-5"),
            ("claude-3.5-haiku", "claude-3-5-haiku"),
            ("claude-3.7-sonnet", "claude-3-7-sonnet"),
        ] {
            assert_eq!(
                provider_model_pricing("anthropic", dotted),
                provider_model_pricing("anthropic", dashed),
                "{dotted} vs {dashed}"
            );
            assert!(
                provider_model_pricing("anthropic", dotted).is_some(),
                "{dotted}"
            );
        }
    }

    #[test]
    fn unknown_claude_tier_is_unpriced_instead_of_assumed_sonnet() {
        // An unknown family, and unknown versions of real families: each must
        // stay unpriced rather than borrow the nearest known tier's rate.
        for model in [
            "claude-foo-9",
            "claude-opus-9",
            "claude-opus-5-6",
            "claude-sonnet-5-1",
            "claude-haiku-5",
            "claude-fable-5-3",
            "claude-mythos-preview",
            "claude-instant-1.2",
        ] {
            assert!(
                provider_model_pricing("anthropic", model).is_none(),
                "{model} must stay unpriced"
            );
        }
        assert!(provider_model_pricing("bedrock", "us.anthropic.claude-opus-5-6").is_none());
        assert!(provider_model_pricing("bedrock", "us.anthropic.claude-foo-9-v1:0").is_none());
    }

    #[test]
    fn non_claude_bedrock_model_is_unpriced() {
        assert!(provider_model_pricing("bedrock", "amazon.titan-text-express-v1").is_none());
        assert!(provider_model_pricing("bedrock", "meta.llama3-70b-instruct-v1:0").is_none());
    }

    #[test]
    fn model_cost_with_cache_prices_every_bucket() {
        // Sonnet rates: input $3/M, output $15/M, cache_read $0.30/M,
        // cache_write $3.75/M. Hand-computed for:
        //   input 1,000,000  -> 1,000,000 * 3.00 / 1e6 = 3.00
        //   output 200,000   ->   200,000 * 15.0 / 1e6 = 3.00
        //   cache_read 500,000 -> 500,000 * 0.30 / 1e6 = 0.15
        //   cache_creation 100,000 -> 100,000 * 3.75 / 1e6 = 0.375
        //   total = 6.525
        let tc = model_cost_with_cache(
            "anthropic",
            "claude-sonnet-4-20250514",
            1_000_000,
            200_000,
            500_000,
            100_000,
        )
        .unwrap();
        assert!((tc.cost - 6.525).abs() < 1e-9, "got {}", tc.cost);
        assert!(!tc.cache_excluded);
    }

    #[test]
    fn model_cost_with_cache_flags_excluded_when_model_has_no_cache_rate() {
        // zai has input/output rates but no cache pricing. A turn with cache
        // tokens prices only input+output and flags the exclusion.
        // glm-5.2: input $1.40/M, output $4.40/M.
        //   input 1,000,000 -> 1.40 ; output 0 -> 0 ; cache omitted.
        let tc = model_cost_with_cache("zai", "glm-5.2", 1_000_000, 0, 900_000, 0).unwrap();
        assert!((tc.cost - 1.40).abs() < 1e-9, "got {}", tc.cost);
        assert!(tc.cache_excluded);
    }

    #[test]
    fn model_cost_with_cache_no_flag_when_no_cache_tokens() {
        let tc = model_cost_with_cache("zai", "glm-5.2", 1_000_000, 0, 0, 0).unwrap();
        assert!(!tc.cache_excluded);
    }

    #[test]
    fn model_cost_with_cache_is_none_for_unpriced_pair() {
        assert!(model_cost_with_cache("ollama", "llama3", 10, 10, 5, 5).is_none());
    }

    /// Two of these are live providers (`claude_code`, `codex`) and two are
    /// historical (`gemini_cli`, `cursor_agent`, whose names survive only in
    /// stored usage rows — `session_manager::resolve_grain_pricing` reads
    /// `row.provider` straight back out of the `provider` column). In both
    /// cases a per-token price would be fabricated, because the run billed the
    /// user's own CLI subscription rather than a metered API. So all four must
    /// stay unpriced on every entry point — including `estimate_cost_usd`,
    /// which once reached the canonical catalog on its own rather than through
    /// `blocks_fallback_pricing`.
    #[test]
    fn a_cli_agent_provider_is_never_priced_on_any_entry_point() {
        for (provider, model) in [
            ("claude_code", "claude-sonnet-4-20250514"),
            ("codex", "gpt-5.5"),
            ("gemini_cli", "gemini-2.5-flash"),
            ("cursor_agent", "gpt-5"),
        ] {
            assert!(
                provider_model_pricing(provider, model).is_none(),
                "{provider}/{model} must not be priced"
            );
            assert!(
                resolve_pricing_with_metadata(provider, model, None).is_none(),
                "{provider}/{model} must not be priced on the async path"
            );
            assert!(
                estimate_cost_usd(provider, model, 1_000_000, 1_000_000).is_none(),
                "{provider}/{model} must not be given an estimated cost"
            );
        }

        // The two live providers are registered, so the async path really does
        // hand `resolve_pricing_with_metadata` their `ProviderMetadata` — the
        // `None` case above does not cover the path production takes. The
        // metadata is built inline rather than pulled from the provider modules
        // so this test stays a test of *pricing*: it must fail if the block is
        // dropped, whatever those modules happen to declare, and priced models
        // here are the hostile input (a real provider listing a cost is exactly
        // the regression to catch).
        for (provider, model) in [
            ("claude_code", "claude-sonnet-4-20250514"),
            ("codex", "gpt-5.5"),
        ] {
            let metadata = ProviderMetadata::with_models(
                provider,
                provider,
                "test",
                model,
                vec![ModelInfo::with_cost(model, 200_000, 0.000_001, 0.000_005)],
                "",
                vec![],
            );
            assert!(
                resolve_pricing_with_metadata(provider, model, Some(&metadata)).is_none(),
                "{provider}/{model} must not be priced from provider metadata"
            );
        }
    }

    const JOEY: &str = "decision-models/baseten-joey-2b-latest";
    const ELEPHANT: &str = "decision-models/baseten-elephant-9b-latest";
    const MAMMOTH: &str = "decision-models/baseten-mammoth-27b-latest";

    #[test]
    fn baseten_decision_models_bill_input_only() {
        for (slug, per_million) in [(JOEY, 0.01), (ELEPHANT, 0.035), (MAMMOTH, 0.10)] {
            let pricing = provider_model_pricing("baseten_decision", slug)
                .unwrap_or_else(|| panic!("{slug} is priced"));
            assert!(
                (pricing.input_token_cost - per_million / 1_000_000.0).abs() < 1e-18,
                "{slug}: {pricing:?}"
            );
            assert_eq!(pricing.output_token_cost, 0.0, "{slug}: output is free");
            assert_eq!(
                pricing.context_length,
                u32::try_from(crate::providers::decision::catalog::BASETEN_DECISION_CONTEXT).ok()
            );
            // The async path, which the Usage panel and `/config/pricing` take,
            // gives the same price.
            assert_eq!(
                resolve_pricing_with_metadata("baseten_decision", slug, None),
                Some(pricing)
            );
        }
        // One million input tokens and three output tokens on joey-1: $0.01.
        let cost = model_cost("baseten_decision", JOEY, 1_000_000, 3).unwrap();
        assert!((cost - 0.01).abs() < 1e-12, "got {cost}");
        let cost = estimate_cost_usd("baseten_decision", MAMMOTH, 1_200_000, 600).unwrap();
        assert!((cost - 0.12).abs() < 1e-12, "got {cost}");
    }

    /// A decision chat binds the alias (`baseten_decision/joey-1`) while the
    /// decision log records the slug, so the footer's fallback, which prices
    /// the chat's bound model, must find the same price under either name.
    #[test]
    fn a_decision_alias_prices_like_its_slug() {
        for known in crate::providers::decision::catalog::BASETEN_DECISION_MODELS {
            assert_eq!(
                provider_model_pricing("baseten_decision", known.name),
                provider_model_pricing("baseten_decision", known.slug),
                "{}",
                known.name
            );
            assert!(provider_model_pricing("baseten_decision", known.name).is_some());
        }
        assert!(provider_model_pricing("baseten_decision", "JOEY-1").is_some());
    }

    #[test]
    fn bundled_decision_prices_cover_every_known_slug() {
        for known in crate::providers::decision::catalog::BASETEN_DECISION_MODELS {
            assert!(
                BASETEN_DECISION_PRICING
                    .iter()
                    .any(|(slug, _)| *slug == known.slug),
                "{} has no bundled price",
                known.slug
            );
        }
        // And the chat table stays free of them (its drift guard compares it
        // with the declarative JSON, which lists no decision model).
        for (slug, _) in BASETEN_DECISION_PRICING {
            assert!(!BASETEN_SYNC_PRICING.iter().any(|row| row.0 == *slug));
        }
    }

    /// The decision providers never fall through to the canonical catalog: an
    /// Ollama decision tag named like a catalog model would otherwise be given
    /// that model's list price, and a Baseten slug this release does not know
    /// is unknown, not priced by a guess.
    #[test]
    fn decision_providers_never_take_a_catalog_price() {
        // An unknown provider's tag reaches the catalog through its provider
        // prefix (`qwen-qwen-plus` is `qwen/qwen-plus`).
        let catalog_model = "qwen-qwen-plus";
        assert!(
            crate::providers::canonical::maybe_get_canonical_model(
                "ollama_decision",
                catalog_model
            )
            .is_some(),
            "the catalog must hold a record for the tag, or this proves nothing"
        );
        for (provider, model) in [
            ("ollama_decision", catalog_model),
            ("ollama_decision", "tev1:0.8b"),
            ("baseten_decision", catalog_model),
            (
                "baseten_decision",
                "decision-models/baseten-unknown-1b-latest",
            ),
        ] {
            assert!(
                provider_model_pricing(provider, model).is_none(),
                "{provider}/{model} must not be priced"
            );
            assert!(
                resolve_pricing_with_metadata(provider, model, None).is_none(),
                "{provider}/{model} must not be priced on the async path"
            );
            assert!(estimate_cost_usd(provider, model, 1_000, 1).is_none());
        }
    }

    fn usage_of(input: i32, output: i32, cache_read: i32) -> crate::providers::base::Usage {
        crate::providers::base::Usage::new(Some(input), Some(output), Some(input + output))
            .with_cache(Some(cache_read), None)
    }

    #[test]
    fn a_long_sol_prompt_bills_the_whole_request_at_the_long_context_rate() {
        // 300k fresh input, 1k output on Sol ($4/$20): over 272k, so $8/$30.
        for (provider, model) in [
            ("openai", "gpt-5.6-sol"),
            ("openai", "gpt-5.6"),
            ("azure_openai", "gpt-5.6-sol-2026-07-09"),
            ("versa_azure", "gpt-5.6-sol-2026-07-09"),
            ("versa_azure", "GPT-5.6-SOL-2026-07-09"),
        ] {
            let long = request_cost(provider, model, &usage_of(300_000, 1_000, 0)).unwrap();
            assert!(long.long_context, "{provider}/{model}");
            assert!(
                (long.cost - (300_000.0 * 8.0 + 1_000.0 * 30.0) / 1e6).abs() < 1e-9,
                "{provider}/{model}: {}",
                long.cost
            );

            let short = request_cost(provider, model, &usage_of(200_000, 1_000, 0)).unwrap();
            assert!(!short.long_context, "{provider}/{model}");
            assert!(
                (short.cost - (200_000.0 * 4.0 + 1_000.0 * 20.0) / 1e6).abs() < 1e-9,
                "{provider}/{model}: {}",
                short.cost
            );
        }
    }

    #[test]
    fn cached_tokens_count_toward_the_prompt_and_bill_at_the_tier() {
        // 100k fresh + 200k cached = a 300k prompt: long context. Cached input
        // is $0.40 base, $0.80 long.
        let cost = request_cost(
            "versa_azure",
            "gpt-5.6-sol-2026-07-09",
            &usage_of(100_000, 0, 200_000),
        )
        .unwrap();
        assert!(cost.long_context);
        assert!(!cost.cache_excluded);
        let want = (100_000.0 * 8.0 + 200_000.0 * 0.80) / 1e6;
        assert!((cost.cost - want).abs() < 1e-9, "{}", cost.cost);

        // Exactly at the threshold is the base rate.
        let at = request_cost("openai", "gpt-6-sol", &usage_of(72_000, 0, 200_000)).unwrap();
        assert!(!at.long_context);
        let want = (72_000.0 * 2.0 + 200_000.0 * 0.20) / 1e6;
        assert!((at.cost - want).abs() < 1e-9, "{}", at.cost);
    }

    #[test]
    fn every_tiered_gpt_model_has_the_openai_tier_and_cache_rate() {
        for model in OPENAI_TIERED_GPT_MODELS {
            for provider in ["openai", "azure_openai", "versa_azure"] {
                if is_november_gpt(model) && provider != "openai" {
                    assert_eq!(long_context_tier(provider, model), None);
                    assert!(provider_model_pricing(provider, model).is_none());
                    continue;
                }
                assert_eq!(
                    long_context_tier(provider, model),
                    Some(OPENAI_LONG_CONTEXT),
                    "{provider}/{model}"
                );
                let pricing = provider_model_pricing(provider, model)
                    .unwrap_or_else(|| panic!("{provider}/{model} must be priced"));
                let read = pricing.cache_read_cost.expect("cache read rate");
                assert!(
                    (read
                        - pricing.input_token_cost
                            * if is_november_gpt(model) { 0.05 } else { 0.1 })
                    .abs()
                        < 1e-18,
                    "{provider}/{model}"
                );
            }
        }
        // The dated Versa and Azure deployment names resolve too.
        for (provider, model) in [
            ("versa_azure", "gpt-5.6-terra-2026-07-09"),
            ("versa_azure", "gpt-5.6-luna-2026-07-09"),
            ("versa_azure", "gpt-5.5-2026-04-24"),
            ("azure_openai", "gpt-6-astra-2026-09-03"),
        ] {
            assert!(
                long_context_tier(provider, model).is_some(),
                "{provider}/{model}"
            );
            assert!(
                provider_model_pricing(provider, model)
                    .and_then(|p| p.cache_read_cost)
                    .is_some(),
                "{provider}/{model}"
            );
        }
    }

    #[test]
    fn gpt_5_6_cache_writes_are_1_25x_and_others_have_none() {
        let sol = provider_model_pricing("versa_azure", "gpt-5.6-sol-2026-07-09").unwrap();
        assert!((sol.cache_read_cost.unwrap() - 0.40e-6).abs() < 1e-15);
        assert!((sol.cache_write_cost.unwrap() - 5.0e-6).abs() < 1e-15);
        let gpt6 = provider_model_pricing("openai", "gpt-6-sol").unwrap();
        assert!((gpt6.cache_read_cost.unwrap() - 0.20e-6).abs() < 1e-15);
        assert_eq!(gpt6.cache_write_cost, None);
    }

    #[test]
    fn untiered_models_and_providers_keep_a_single_flat_rate() {
        for (provider, model) in [
            // Not in OpenAI's long-context table.
            ("openai", "gpt-4o"),
            ("versa_azure", "gpt-5.4-mini-2026-03-17"),
            ("openai", "gpt-5.5-pro"),
            // Same model through a provider whose pass-through is unconfirmed.
            ("openrouter", "openai/gpt-5.6-sol"),
            ("anthropic", "claude-opus-5-5"),
            // The rest of the Claude 5.5 generation, and the Haiku before it,
            // bill one rate at any prompt size.
            ("versa_bedrock", "us.anthropic.claude-opus-5-5"),
            ("versa_bedrock", "us.anthropic.claude-sonnet-5-5"),
            ("anthropic", "claude-haiku-4-5"),
            (
                "versa_bedrock",
                "us.anthropic.claude-haiku-4-5-20251001-v1:0",
            ),
            // A name that only contains a tiered one.
            ("openai", "gpt-5.6-sol-mini"),
        ] {
            assert_eq!(
                long_context_tier(provider, model),
                None,
                "{provider}/{model}"
            );
        }
        // gpt-4o keeps no cache rate: its cached discount is not 0.1x.
        assert_eq!(
            provider_model_pricing("openai", "gpt-4o")
                .unwrap()
                .cache_read_cost,
            None
        );
        // An unpriced pair stays unpriced however large the prompt.
        assert!(request_cost("bedrock", "us.openai.gpt-6-sol", &usage_of(500_000, 1, 0)).is_none());
    }

    /// Haiku 5.5's second card, on every provider that prices it: a whole
    /// request over 100K prompt tokens (fresh plus cache read plus cache
    /// write) bills $0.50 / $2.50 and 5x cache rates; exactly 100K is the
    /// short card. `claude_code` is subscription-billed and stays unpriced.
    #[test]
    fn haiku_5_5_bills_its_second_card_above_100k() {
        for (provider, model) in [
            ("anthropic", "claude-haiku-5-5"),
            ("aws_bedrock", "us.anthropic.claude-haiku-5-5"),
            ("bedrock", "us.anthropic.claude-haiku-5-5"),
            ("versa_bedrock", "us.anthropic.claude-haiku-5-5"),
            ("openrouter", "anthropic/claude-haiku-5.5"),
        ] {
            assert_eq!(
                long_context_tier(provider, model),
                Some(HAIKU_5_5_LONG_CONTEXT),
                "{provider}/{model}"
            );
            // 100k fresh + 50k cache read = a 150k prompt.
            let long = request_cost(provider, model, &usage_of(100_000, 1_000, 50_000)).unwrap();
            assert!(long.long_context, "{provider}/{model}");
            let want = (100_000.0 * 0.50 + 1_000.0 * 2.50 + 50_000.0 * 0.05) / 1e6;
            assert!(
                (long.cost - want).abs() < 1e-12,
                "{provider}/{model}: {}",
                long.cost
            );

            let at = request_cost(provider, model, &usage_of(60_000, 1_000, 40_000)).unwrap();
            assert!(!at.long_context, "{provider}/{model}");
            let want = (60_000.0 * 0.10 + 1_000.0 * 0.50 + 40_000.0 * 0.01) / 1e6;
            assert!(
                (at.cost - want).abs() < 1e-12,
                "{provider}/{model}: {}",
                at.cost
            );
        }
        assert!(
            request_cost("claude_code", "claude-haiku-5-5", &usage_of(150_000, 1, 0)).is_none()
        );
    }

    /// The tier's provider list and the pricing arm that names the same set
    /// cannot drift: every provider the helper names prices Haiku 5.5 through
    /// `claude_family_pricing`, and a neighbouring one does not.
    #[test]
    fn the_claude_family_provider_list_matches_the_pricing_arm() {
        for provider in [
            "anthropic",
            "claude",
            "bedrock",
            "aws_bedrock",
            "aws-bedrock",
            "versa_bedrock",
        ] {
            assert!(prices_with_claude_family(provider), "{provider}");
            assert_eq!(
                explicit_provider_model_pricing(provider, "claude-haiku-5-5"),
                claude_family_pricing("claude-haiku-5-5"),
                "{provider}"
            );
        }
        for provider in ["openrouter", "gcp_vertex_ai", "databricks", "claude_code"] {
            assert!(!prices_with_claude_family(provider), "{provider}");
        }
    }

    #[test]
    fn xai_grok_bills_its_documented_200k_tier() {
        let long = request_cost("xai", "grok-4.7", &usage_of(250_000, 1_000, 0)).unwrap();
        assert!(long.long_context);
        assert!((long.cost - (250_000.0 * 4.0 + 1_000.0 * 12.0) / 1e6).abs() < 1e-9);
        let short = request_cost("xai", "grok-4.7", &usage_of(199_999, 1_000, 0)).unwrap();
        assert!(!short.long_context);
        assert_eq!(long_context_tier("xai", "grok-4.3"), Some(XAI_LONG_CONTEXT));
    }

    #[test]
    fn every_tier_threshold_is_a_ledger_band() {
        let mut tiers = vec![
            OPENAI_LONG_CONTEXT,
            XAI_LONG_CONTEXT,
            HAIKU_5_5_LONG_CONTEXT,
        ];
        tiers.extend(long_context_tier("openai", "gpt-6-sol"));
        for tier in tiers {
            assert!(
                LONG_CONTEXT_THRESHOLDS.contains(&tier.threshold_prompt_tokens),
                "{} is not a band",
                tier.threshold_prompt_tokens
            );
            // Band and prompt agree on both sides of the threshold.
            for prompt in [
                0,
                tier.threshold_prompt_tokens - 1,
                tier.threshold_prompt_tokens,
                tier.threshold_prompt_tokens + 1,
                5_000_000,
            ] {
                assert_eq!(
                    tier.applies_to_band(prompt_band(prompt)),
                    tier.applies_to_prompt(prompt),
                    "prompt {prompt}"
                );
            }
        }
        assert!(LONG_CONTEXT_THRESHOLDS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn prompt_bands_split_at_each_threshold() {
        assert_eq!(prompt_band(0), 0);
        assert_eq!(prompt_band(100_000), 0);
        assert_eq!(prompt_band(100_001), 100_000);
        assert_eq!(prompt_band(200_000), 200_000);
        assert_eq!(prompt_band(200_001), 200_000);
        assert_eq!(prompt_band(272_000), 200_000);
        assert_eq!(prompt_band(272_001), 272_000);
        assert_eq!(prompt_band(1_000_000), 272_000);
    }

    #[test]
    fn date_suffixes_are_stripped_only_when_they_are_dates() {
        assert_eq!(without_date_suffix("gpt-5.6-sol-2026-07-09"), "gpt-5.6-sol");
        assert_eq!(without_date_suffix("gpt-5.6-sol"), "gpt-5.6-sol");
        assert_eq!(
            without_date_suffix("gpt-5.6-sol-2026-07-xx"),
            "gpt-5.6-sol-2026-07-xx"
        );
        assert_eq!(without_date_suffix("-2026-07-09"), "-2026-07-09");
        assert_eq!(without_date_suffix("é"), "é");
    }

    #[tokio::test]
    async fn openai_cache_rates_hold_on_the_async_path() {
        for (provider, model) in [
            ("openai", "gpt-5.6-sol"),
            ("versa_azure", "gpt-5.6-sol-2026-07-09"),
            ("azure_openai", "gpt-6-sol-2026-09-22"),
        ] {
            let sync = provider_model_pricing(provider, model).unwrap();
            let resolved = resolved_provider_model_pricing(provider, model)
                .await
                .unwrap();
            assert_eq!(sync, resolved, "{provider}/{model}");
        }
    }
}
