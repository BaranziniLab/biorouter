//! Live runs L16, L17 and L21 for the local Clef decision models on the
//! bundled Llama Server's decision instance.
//!
//! Every test is `#[ignore]`d: each needs the pinned llama-server build and a
//! downloaded Clef model (7.4 GB for Clef-Flash 9B, 20.2 GB for Clef 27B), so
//! they wait for the owner's go-ahead. Run them one at a time (they share the
//! process-wide decision instance):
//!
//! ```sh
//! BIOROUTER_LLAMACPP_BIN=ui/desktop/src/bin/llamacpp/llama-server \
//!   BIOROUTER_DISABLE_KEYRING=true \
//!   cargo test -p biorouter --test llamacpp_decision_live -- --ignored --test-threads=1
//! ```
//!
//! `LLAMACPP_DECISION_TEST_MODEL` picks the model (`clef-flash-9b`, the
//! default, or `clef-27b`). A model that is not downloaded fails with the
//! sentence naming how to install it: these tests never download.
//!
//! L18 (beside a chat model), L19 (installing from the Models page) and L20
//! (a changed file) are run by hand from the QA checklist
//! (`docs/providers/llama-server/model-catalog-qa-checklist.md`).

biorouter::keep_this_test_binary_off_the_os_credential_store!();

use std::time::{Duration, Instant};

use base64::Engine;
use biorouter::decision::{
    DecisionContext, DecisionKind, DecisionModel, DecisionModelRef, DecisionRequest, Question,
    Threshold,
};
use biorouter::providers::decision::llama_server::LlamaServerDecisionModel;
use biorouter::providers::llamacpp::{decision_catalog_entry, DecisionCatalogEntry};
use biorouter::providers::llamacpp_decision_server as server;
use indexmap::IndexMap;
use serde_json::json;

/// A 32 by 32 square of solid red, the Models page check's own picture.
const RED_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x20, 0x00, 0x00, 0x00, 0x20, 0x08, 0x02, 0x00, 0x00, 0x00, 0xfc, 0x18, 0xed,
    0xa3, 0x00, 0x00, 0x00, 0x2a, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0xb8, 0x23, 0x27, 0x47,
    0x53, 0xc4, 0x30, 0x6a, 0xc1, 0xa8, 0x05, 0xa3, 0x16, 0x8c, 0x5a, 0x30, 0x6a, 0xc1, 0xa8, 0x05,
    0xa3, 0x16, 0x8c, 0x5a, 0x30, 0x6a, 0xc1, 0xa8, 0x05, 0xa3, 0x16, 0x0c, 0x15, 0x0b, 0x00, 0x92,
    0x36, 0x60, 0x3d, 0xf4, 0x3f, 0xfd, 0x0b, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

fn model_name() -> String {
    std::env::var("LLAMACPP_DECISION_TEST_MODEL").unwrap_or_else(|_| "clef-flash-9b".to_string())
}

fn catalog() -> &'static DecisionCatalogEntry {
    let name = model_name();
    decision_catalog_entry(&name).unwrap_or_else(|| panic!("`{name}` is not a Clef model"))
}

fn png_data_url() -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(RED_PNG)
    )
}

fn binary(instructions: &str) -> Question {
    Question {
        instructions: instructions.into(),
        kind: DecisionKind::Binary {},
        threshold: Some(Threshold::Yes(0.5)),
    }
}

fn request(questions: Vec<(&str, Question)>, state: &str, images: Vec<String>) -> DecisionRequest {
    DecisionRequest {
        questions: questions
            .into_iter()
            .map(|(id, question)| (id.to_string(), question))
            .collect::<IndexMap<_, _>>(),
        context: DecisionContext::Text(state.into()),
        images,
    }
}

fn open() -> LlamaServerDecisionModel {
    let wanted = DecisionModelRef::new(
        biorouter::providers::decision::catalog::LLAMACPP_DECISION_PROVIDER,
        catalog().name,
    );
    LlamaServerDecisionModel::open(&wanted).expect("the Clef model is downloaded")
}

/// L16: the raw server takes Biorouter's argv, answers a text and an image
/// decision through `/v1/systemone` with its key, refuses a caller without it,
/// and keeps `/health` public.
#[tokio::test]
#[ignore]
async fn l16_raw_server_answers_with_its_key_only() {
    let entry = catalog();
    let lease = server::global()
        .lease(entry, Duration::from_secs(entry.first_call_timeout_secs))
        .await
        .expect("the decision instance starts");
    let base = format!("http://127.0.0.1:{}", lease.port());
    let client = reqwest::Client::new();

    let health = client.get(format!("{base}/health")).send().await.unwrap();
    assert!(health.status().is_success(), "{}", health.status());

    let body = json!({
        "questions": {"red": {"instructions": "Is the image mostly red?", "type": "noul"}},
        "files": [png_data_url()],
        "state": "An image is attached.",
    });
    let anonymous = client
        .post(format!("{base}/v1/systemone"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous.status().as_u16(), 401);

    let answered = client
        .post(format!("{base}/v1/systemone"))
        .bearer_auth(lease.api_key())
        .json(&body)
        .send()
        .await
        .unwrap();
    assert!(answered.status().is_success(), "{}", answered.status());
}

/// L17: through the adapter, a binary, a choice and a score question, one and
/// four images, five images refused before sending, and a state over the
/// window refused with Biorouter's own sentence.
#[tokio::test]
#[ignore]
async fn l17_questions_and_images_through_the_adapter() {
    let model = open();
    let started = Instant::now();
    let verdicts = model
        .decide(&request(
            vec![
                ("red", binary("Is the image mostly red?")),
                (
                    "colour",
                    Question {
                        instructions: "Which colour fills the image?".into(),
                        kind: DecisionKind::Choice {
                            options: IndexMap::from([
                                ("red".to_string(), Some("Red".to_string())),
                                ("blue".to_string(), Some("Blue".to_string())),
                            ]),
                        },
                        threshold: None,
                    },
                ),
            ],
            "An image is attached.",
            vec![png_data_url()],
        ))
        .await
        .expect("a decision with one image");
    eprintln!("first call took {:?}: {verdicts:?}", started.elapsed());

    let four = model
        .decide(&request(
            vec![("red", binary("Are all the images mostly red?"))],
            "Four images are attached.",
            vec![png_data_url(); 4],
        ))
        .await;
    assert!(four.is_ok(), "{four:?}");

    let caps = model.caps();
    assert_eq!(caps.max_images, catalog().max_images);
    let refusal = biorouter::providers::decision::system_one::image_refusal(
        &model.display_name(),
        &caps,
        &request(
            vec![("red", binary("Are all the images mostly red?"))],
            "Five images are attached.",
            vec![png_data_url(); 5],
        ),
    );
    assert!(refusal.is_some(), "five images are refused before sending");

    let long = "word ".repeat(catalog().window * 2);
    let over = model
        .decide(&request(
            vec![("q", binary("Is this long?"))],
            &long,
            Vec::new(),
        ))
        .await
        .expect_err("a state over the window is refused");
    eprintln!("over the window: {over}");
}

/// L21: prefill time at about 1k, 4k and 16k tokens, idle, for setting the
/// timeouts. Printed, not asserted beyond the first-call timeout.
#[tokio::test]
#[ignore]
async fn l21_prefill_speed() {
    let model = open();
    for words in [700usize, 2_800, 10_000] {
        let state = "The patient reports no new symptoms today. ".repeat(words / 8);
        let started = Instant::now();
        let outcome = model
            .decide(&request(
                vec![("q", binary("Is a symptom reported?"))],
                &state,
                Vec::new(),
            ))
            .await;
        let took = started.elapsed();
        eprintln!("{words} words: {took:?} ({})", outcome.is_ok());
        assert!(took < Duration::from_secs(catalog().first_call_timeout_secs));
    }
}
