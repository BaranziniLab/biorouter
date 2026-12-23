//! Issue #56: a schedule that belongs to private work does not run on a public
//! model unless the person decided that it should.
//!
//! The chats live in `SessionManager::instance()`, because `execute_job` reads its
//! schedule's chat through `Agent::new()`, which reads that store. Every schedule
//! has an id of its own, so its run's chat is found by name.

use super::*;
use crate::privacy::SessionClassification;
use tempfile::{tempdir, TempDir};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The refusal, word for word: people read it, and it is listed with the job.
const REFUSED: &str =
    "This run was not started. This schedule belongs to private work, and the model the run would \
     have used is public. Nothing was run. To let it run on a public model from now on, choose \
     Edit on the Scheduler page of the desktop app and save it. If it is paused, you can also \
     resume it there.";

/// A skill no install has, so a run that passes the privacy checks stops at its
/// workflow's own setup, before its model is asked anything.
const MISSING_SKILL: &str = "no-such-skill-private-origin";

/// A model a local Ollama passes on to ollama.com.
const CLOUD_MODEL: &str = "gpt-oss:120b-cloud";

/// A loopback server standing in for the configured default model.
struct DefaultModel {
    server: MockServer,
    settings: HashMap<String, String>,
}

impl DefaultModel {
    /// A commercial provider: public whatever its address.
    async fn public() -> Self {
        let server = MockServer::start().await;
        let chunk = |delta: serde_json::Value, finish: serde_json::Value| {
            serde_json::json!({
                "id": "private-origin-fixture",
                "object": "chat.completion.chunk",
                "model": "gpt-4o-mini",
                "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
            })
        };
        let text = chunk(
            serde_json::json!({"role": "assistant", "content": "Done."}),
            serde_json::Value::Null,
        );
        let end = chunk(serde_json::json!({}), serde_json::json!("stop"));
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(format!("data: {text}\n\ndata: {end}\n\ndata: [DONE]\n\n")),
            )
            .mount(&server)
            .await;
        let settings = settings(&[
            ("BIOROUTER_PROVIDER", "openai"),
            ("BIOROUTER_MODEL", "gpt-4o-mini"),
            ("OPENAI_API_KEY", "synthetic-fixture-key"),
            ("OPENAI_HOST", &server.uri()),
            ("OPENAI_BASE_PATH", "v1/chat/completions"),
        ]);
        Self { server, settings }
    }

    /// A model on this machine: private.
    async fn private() -> Self {
        let server = MockServer::start().await;
        for (route, body) in [
            ("/api/version", serde_json::json!({"version": "0.40.13"})),
            (
                "/api/tags",
                serde_json::json!({"models": [
                    {"name": "llama3.1:8b"},
                    {"name": CLOUD_MODEL},
                ]}),
            ),
        ] {
            Mock::given(method("GET"))
                .and(path(route))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&server)
                .await;
        }
        Mock::given(method("POST"))
            .and(path("/api/show"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "capabilities": ["completion", "tools"],
                "model_info": {"general.architecture": "llama", "llama.context_length": 131072}
            })))
            .mount(&server)
            .await;
        let settings = settings(&[
            ("BIOROUTER_PROVIDER", "ollama"),
            ("BIOROUTER_MODEL", "llama3.1:8b"),
            ("OLLAMA_HOST", &server.uri()),
        ]);
        Self { server, settings }
    }

    /// The provider for models on this machine, set to a model that does not run on it:
    /// private by the provider's name and public by the model a run would use.
    async fn private_by_name_only() -> [(&'static str, Self); 2] {
        let mut cloud = Self::private().await;
        cloud.set("BIOROUTER_MODEL", CLOUD_MODEL);
        let mut elsewhere = Self::private().await;
        let port = elsewhere.server.address().port();
        elsewhere.set("OLLAMA_HOST", &format!("http://0.0.0.0:{port}"));
        [
            ("a cloud model", cloud),
            ("a server that is not this machine", elsewhere),
        ]
    }

    fn set(&mut self, key: &str, value: &str) {
        self.settings.insert(key.to_string(), value.to_string());
    }

    async fn requests(&self) -> usize {
        self.server.received_requests().await.unwrap().len()
    }
}

fn settings(entries: &[(&str, &str)]) -> HashMap<String, String> {
    entries
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

/// What is left of the chat a schedule was made from.
#[derive(Debug, Clone, Copy)]
enum Maker {
    /// The schedule names no chat.
    Nobody,
    Deleted,
    /// Still there, private or not, recording no model.
    NoModel {
        private: bool,
    },
    /// Still there and private, and recording a public model.
    PrivateOnAPublicModel,
}

async fn chat(name: &str, model: Option<(&str, &str)>, private: bool) -> String {
    let sessions = SessionManager::instance();
    let id = sessions
        .create_session(std::env::temp_dir(), name.to_string(), SessionType::User)
        .await
        .unwrap()
        .id;
    let mut update = sessions.update(&id);
    if let Some((provider, model)) = model {
        update = update
            .provider_name(provider)
            .model_config(crate::model::ModelConfig::new(model).unwrap());
    }
    if private {
        update = update.raise_privacy(SessionClassification::Private, "turn:versa_azure");
    }
    update.apply().await.unwrap();
    id
}

/// One schedule and the folder its workflow lives in.
struct Fixture {
    dir: TempDir,
    job: ScheduledJob,
}

impl Fixture {
    async fn new(maker: Maker, armed: Option<bool>, earlier_run: Option<bool>) -> Self {
        let dir = tempdir().unwrap();
        let workflow = dir.path().join("origin.yaml");
        fs::write(
            &workflow,
            "version: 1.0.0\ntitle: Origin\ndescription: probe\nprompt: Say done.\nextensions: []\n",
        )
        .unwrap();
        let id = format!("origin-{}", uuid::Uuid::new_v4().simple());
        let creator_session_id = match maker {
            Maker::Nobody => None,
            Maker::Deleted => {
                let id = chat("a chat that is deleted", None, armed == Some(true)).await;
                SessionManager::instance()
                    .delete_session(&id)
                    .await
                    .unwrap();
                Some(id)
            }
            Maker::NoModel { private } => Some(chat("a chat with no model", None, private).await),
            Maker::PrivateOnAPublicModel => Some(
                chat(
                    "a private chat on a public model",
                    Some(("openai", "gpt-4o-mini")),
                    true,
                )
                .await,
            ),
        };
        if let Some(private) = earlier_run {
            let sessions = SessionManager::instance();
            let run = chat("an earlier run", None, private).await;
            sessions
                .update(&run)
                .session_type(SessionType::Scheduled)
                .schedule_id(Some(id.clone()))
                .apply()
                .await
                .unwrap();
        }
        let job = ScheduledJob {
            id,
            source: workflow.to_string_lossy().into_owned(),
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            run_count: 0,
            max_runs: None,
            creator_session_id,
            last_error: None,
            last_attempt: None,
            owns_source: None,
            armed_with_private_reach: armed,
            accepted_public_model: None,
        };
        Self { dir, job }
    }

    /// A run of it that passes every privacy check stops at a missing skill.
    fn stopping_at_setup(self) -> Self {
        fs::write(
            &self.job.source,
            format!(
                "version: 1.0.0\ntitle: Origin\ndescription: probe\nprompt: Say done.\n\
                 extensions: []\nskills:\n- {MISSING_SKILL}\n"
            ),
        )
        .unwrap();
        self
    }

    async fn run(&self, settings: &HashMap<String, String>) -> Result<String> {
        run(self.job.clone(), settings).await
    }

    async fn preflight(
        &self,
        settings: &HashMap<String, String>,
        enforced: bool,
    ) -> Option<&'static str> {
        crate::config::with_config_overrides(
            settings.clone(),
            scheduled_run_preflight(
                &self.job,
                &SessionManager::instance(),
                enforced,
                self.job.armed_with_private_reach,
            ),
        )
        .await
    }

    /// What the Scheduler page's two routes do for a request that carries the person's
    /// own proof: Resume for a paused schedule, and a save without a change for any
    /// other. The schedule as this process holds it afterwards, and as its file does.
    async fn pressed_by_the_person(&self, settings: &HashMap<String, String>) -> [ScheduledJob; 2] {
        self.pressed(settings, true).await
    }

    /// The same resume or save from a caller with private reach that is not the person's
    /// own proof: a private chat, or an approval card.
    async fn resumed(&self, settings: &HashMap<String, String>) -> [ScheduledJob; 2] {
        self.pressed(settings, false).await
    }

    async fn pressed(
        &self,
        settings: &HashMap<String, String>,
        by_the_person: bool,
    ) -> [ScheduledJob; 2] {
        let file = self.dir.path().join("schedule.json");
        let scheduler = Scheduler::new(file.clone(), Arc::new(SessionManager::instance()))
            .await
            .unwrap();
        scheduler
            .add_scheduled_job(self.job.clone(), false)
            .await
            .unwrap();
        let (id, cron) = (&self.job.id, self.job.cron.clone());
        crate::config::with_config_overrides(settings.clone(), async {
            if self.job.paused {
                scheduler.unpause_schedule_armed(id, Some(true)).await?;
            } else {
                scheduler
                    .update_schedule_armed(id, cron, Some(true))
                    .await?;
            }
            if by_the_person {
                scheduler.accept_public_model(id).await?;
            }
            Ok::<_, SchedulerError>(())
        })
        .await
        .unwrap();
        let held = scheduler.list_scheduled_jobs().await.remove(0);
        let stored = serde_json::from_str::<Vec<ScheduledJob>>(&fs::read_to_string(&file).unwrap())
            .unwrap()
            .remove(0);
        [held, stored]
    }

    /// The chats runs of this schedule started, whatever became of them.
    async fn chats_started(&self) -> Vec<String> {
        SessionManager::instance()
            .list_sessions_by_types_including_empty(&[SessionType::Scheduled])
            .await
            .unwrap()
            .into_iter()
            .filter(|chat| chat.name == format!("Scheduled job: {}", self.job.id))
            .map(|chat| chat.id)
            .collect()
    }
}

/// One run, on a task of its own as a timer tick and Run now have it, so a whole
/// turn is not polled on top of the test's own frame.
async fn run(job: ScheduledJob, settings: &HashMap<String, String>) -> Result<String> {
    let id = job.id.clone();
    let standing = job.armed_with_private_reach;
    let run = tokio::spawn(crate::config::with_config_overrides(
        settings.clone(),
        Box::pin(execute_job(
            job,
            standing,
            Arc::new(Mutex::new(JobsMap::new())),
            id,
            CancellationToken::new(),
        )),
    ));
    tokio::time::timeout(std::time::Duration::from_secs(60), run)
        .await
        .expect("a loopback run settles")
        .expect("the run does not panic")
}

/// `job` after a run of it ended with `result`, as the scheduler records it.
fn after_the_run(mut job: ScheduledJob, result: &Result<String>) -> ScheduledJob {
    RunCompletion::from_result(result, Utc::now()).apply(&mut job);
    job
}

/// The refusal a run ended with, when it was one.
fn refusal(result: &Result<String>) -> Option<&'static str> {
    result
        .as_ref()
        .err()?
        .downcast_ref::<ScheduledRunRefused>()
        .map(|refused| refused.0)
}

/// Every schedule that belongs to private work, by the evidence that says so.
fn private_work() -> [(&'static str, Maker, Option<bool>, Option<bool>); 6] {
    [
        (
            "its private chat was deleted",
            Maker::Deleted,
            Some(true),
            None,
        ),
        (
            "its private chat records no model",
            Maker::NoModel { private: true },
            Some(true),
            None,
        ),
        (
            "its private chat records no model, saved before the record",
            Maker::NoModel { private: true },
            None,
            None,
        ),
        (
            "its chat was deleted, saved before the record, with a private run",
            Maker::Deleted,
            None,
            Some(true),
        ),
        (
            "its public chat records no model, with a private run",
            Maker::NoModel { private: false },
            None,
            Some(true),
        ),
        (
            "its private chat records a public model",
            Maker::PrivateOnAPublicModel,
            None,
            None,
        ),
    ]
}

/// Refused, with nothing built, nothing sent and no chat left behind, by the run
/// and by the question `/schedule run` asks first.
#[tokio::test(flavor = "current_thread")]
async fn private_work_does_not_run_on_a_public_model() {
    let model = DefaultModel::public().await;
    // The same model with a header no request can carry: building it fails, so a
    // run that is refused in the sentence's words did not get as far as building it.
    let mut unbuildable = model.settings.clone();
    unbuildable.insert("OPENAI_ORGANIZATION".to_string(), "two\nlines".to_string());
    let built = crate::config::with_config_overrides(
        unbuildable.clone(),
        crate::providers::create(
            "openai",
            crate::model::ModelConfig::new("gpt-4o-mini").unwrap(),
        ),
    )
    .await;
    assert!(built.is_err(), "precondition: this model cannot be built");
    for (label, maker, armed, earlier) in private_work() {
        let fixture = Fixture::new(maker, armed, earlier).await;
        for settings in [&unbuildable, &model.settings] {
            let result = fixture.run(settings).await;
            assert_eq!(refusal(&result), Some(REFUSED), "{label}: {result:?}");
            assert_eq!(
                fixture.preflight(settings, true).await,
                Some(REFUSED),
                "{label}"
            );
        }
        assert_eq!(model.requests().await, 0, "{label}: the model was asked");
        assert!(
            fixture.chats_started().await.is_empty(),
            "{label}: a chat was left behind"
        );
        // The master switch off: nothing here is refused.
        assert_eq!(fixture.preflight(&model.settings, false).await, None);
    }
}

/// The same schedules when the default is private: what each did before.
#[tokio::test(flavor = "current_thread")]
async fn private_work_on_a_private_default_runs_as_it_did() {
    let model = DefaultModel::private().await;
    for (label, maker, armed, earlier) in private_work() {
        if matches!(maker, Maker::PrivateOnAPublicModel) {
            continue;
        }
        let fixture = Fixture::new(maker, armed, earlier)
            .await
            .stopping_at_setup();
        let result = fixture.run(&model.settings).await;
        if armed == Some(true) {
            let error = format!("{:#}", result.expect_err("the skill is missing"));
            assert!(error.contains(MISSING_SKILL), "{label}: {error}");
        } else {
            // Nobody who could reach private work armed it.
            assert_eq!(
                refusal(&result),
                Some(SCHEDULED_RUN_CREATOR_GONE),
                "{label}"
            );
        }
        assert!(fixture.chats_started().await.is_empty(), "{label}");
    }
}

/// Deleting an old public chat does not stop the schedules made in it.
#[tokio::test(flavor = "current_thread")]
async fn a_public_schedule_whose_chat_is_gone_still_runs_on_a_public_default() {
    let model = DefaultModel::public().await;
    for (maker, earlier) in [
        (Maker::Deleted, None),
        (Maker::Deleted, Some(false)),
        (Maker::NoModel { private: false }, Some(false)),
    ] {
        let fixture = Fixture::new(maker, None, earlier).await;
        let before = model.requests().await;
        assert_eq!(fixture.preflight(&model.settings, true).await, None);
        let result = fixture.run(&model.settings).await;
        assert!(result.is_ok(), "{maker:?}: {result:?}");
        assert!(
            model.requests().await > before,
            "{maker:?}: its model was never asked"
        );
        assert_eq!(fixture.chats_started().await.len(), 1, "{maker:?}");
    }
}

/// A schedule no chat made runs on the configured default, as it always has.
#[tokio::test(flavor = "current_thread")]
async fn a_schedule_no_chat_made_is_unchanged() {
    let model = DefaultModel::public().await;
    let fixture = Fixture::new(Maker::Nobody, Some(true), Some(true))
        .await
        .stopping_at_setup();
    assert_eq!(fixture.preflight(&model.settings, true).await, None);
    let error = format!(
        "{:#}",
        fixture
            .run(&model.settings)
            .await
            .expect_err("the skill is missing")
    );
    assert!(error.contains(MISSING_SKILL), "{error}");
}

/// A store that cannot say where a schedule came from is no reason to run it.
#[tokio::test]
async fn an_unreadable_store_is_a_refusal() {
    let dir = tempdir().unwrap();
    let sessions = SessionManager::new(dir.path().to_path_buf());
    let id = sessions
        .create_session(
            dir.path().to_path_buf(),
            "a chat".to_string(),
            SessionType::User,
        )
        .await
        .unwrap()
        .id;
    let mut fixture = Fixture::new(Maker::Nobody, None, None).await;
    fixture.job.creator_session_id = Some(id);
    let model = settings(&[
        ("BIOROUTER_PROVIDER", "openai"),
        ("BIOROUTER_MODEL", "gpt-4o-mini"),
    ]);
    let ask = || {
        crate::config::with_config_overrides(
            model.clone(),
            scheduled_run_preflight(&fixture.job, &sessions, true, None),
        )
    };
    assert_eq!(ask().await, None, "precondition: a readable public chat");
    sqlx::query("ALTER TABLE sessions RENAME TO sessions_away")
        .execute(sessions.storage().pool().await.unwrap())
        .await
        .unwrap();
    assert_eq!(ask().await, Some(REFUSED));
}

/// A `/loop` whose runs are refused keeps its firings, through the real timer and
/// through Run now, and says why on the job.
#[serial_test::serial]
#[tokio::test]
async fn a_refused_loop_keeps_its_firings_and_run_now_says_the_same() {
    let storage = tempdir().unwrap();
    let storage_path = storage.path().join("schedule.json");
    let scheduler = Scheduler::new(storage_path.clone(), Arc::new(SessionManager::instance()))
        .await
        .unwrap();
    let mut fixture = Fixture::new(Maker::PrivateOnAPublicModel, Some(true), None).await;
    fixture.job.cron = "* * * * * *".to_string();
    fixture.job.max_runs = Some(1);
    let id = fixture.job.id.clone();
    scheduler
        .add_scheduled_job(fixture.job.clone(), false)
        .await
        .unwrap();
    let on_disk = || -> ScheduledJob {
        serde_json::from_str::<Vec<ScheduledJob>>(&fs::read_to_string(&storage_path).unwrap())
            .unwrap()
            .remove(0)
    };
    let mut refused = false;
    for _ in 0..600 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        if on_disk().last_error.as_deref() == Some(REFUSED) {
            refused = true;
            break;
        }
    }
    assert!(refused, "the tick was not refused: {:?}", on_disk());
    // More ticks, each refused, none counted.
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    let mut settled = on_disk();
    for _ in 0..600 {
        if !settled.currently_running {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        settled = on_disk();
    }
    assert_eq!(settled.run_count, 0, "a refused tick spent a firing");
    assert!(
        !settled.paused,
        "refused ticks paused a loop that never ran"
    );

    // Run now, by a person: the same sentence, and no decision recorded. The loop still
    // fires every second, and a schedule takes no new time while a run of it is in
    // progress, so ask again until it is between two.
    let mut retimed = false;
    for _ in 0..600 {
        let yearly = "0 0 0 1 1 *".to_string();
        if scheduler.update_schedule(&id, yearly).await.is_ok() {
            retimed = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(retimed, "the loop never took a new time: {:?}", on_disk());
    let pressed = scheduler.run_now_armed(&id, Some(true)).await;
    assert!(
        pressed
            .as_ref()
            .is_err_and(|error| error.to_string().contains(REFUSED)),
        "{pressed:?}"
    );
    let again = scheduler.run_now(&id).await;
    assert!(
        again
            .as_ref()
            .is_err_and(|error| error.to_string().contains(REFUSED)),
        "Run now was taken as the person's decision: {again:?}"
    );
    assert!(fixture.chats_started().await.is_empty());
    scheduler.remove_scheduled_job(&id, false).await.unwrap();
    drop(fixture.dir);
}

/// Every corner of the decision, written out.
#[test]
fn private_work_is_refused_only_on_a_public_model_nobody_accepted() {
    use crate::privacy::ProviderTier::{Private, Public};
    for enforced in [true, false] {
        for private_work in [true, false] {
            for accepted in [None, Some(false), Some(true)] {
                for tier in [Some(Private), Some(Public), None] {
                    let refused =
                        enforced && private_work && accepted != Some(true) && tier == Some(Public);
                    assert_eq!(
                        private_work_refusal(enforced, private_work, accepted, tier),
                        refused.then_some(REFUSED),
                        "{enforced} {private_work} {accepted:?} {tier:?}"
                    );
                }
            }
        }
    }
}

/// The way out: the person's decision lets the next run go, on this model, from
/// then on, and a restart keeps it. Nothing else records it.
#[tokio::test(flavor = "current_thread")]
async fn the_persons_decision_lets_private_work_run_and_survives_a_restart() {
    let model = DefaultModel::public().await;
    let private = DefaultModel::private().await;
    for (label, maker, armed, earlier) in private_work() {
        let fixture = Fixture::new(maker, armed, earlier).await;
        let id = fixture.job.id.clone();
        let file = fixture.dir.path().join("schedule.json");
        let open = || async {
            Scheduler::new(file.clone(), Arc::new(SessionManager::instance()))
                .await
                .unwrap()
        };
        let stored = || -> ScheduledJob {
            serde_json::from_str::<Vec<ScheduledJob>>(&fs::read_to_string(&file).unwrap())
                .unwrap()
                .remove(0)
        };
        let scheduler = open().await;
        scheduler
            .add_scheduled_job(fixture.job.clone(), false)
            .await
            .unwrap();

        // A resume and a re-time by anyone else, and by the person while the
        // schedule's own model is private and nothing is refused.
        for reach in [None, Some(true)] {
            scheduler.unpause_schedule_armed(&id, reach).await.unwrap();
            scheduler
                .update_schedule_armed(&id, "0 0 0 1 1 *".to_string(), reach)
                .await
                .unwrap();
        }
        if !matches!(maker, Maker::PrivateOnAPublicModel) {
            crate::config::with_config_overrides(
                private.settings.clone(),
                scheduler.accept_public_model(&id),
            )
            .await
            .unwrap();
        }
        assert_eq!(stored().accepted_public_model, None, "{label}");
        let refused = run(stored(), &model.settings).await;
        assert_eq!(refusal(&refused), Some(REFUSED), "{label}");
        let (jobs, running) = (&scheduler.jobs, &scheduler.running_tasks);
        assert!(record_run_completion(&file, jobs, running, &id, &refused, false).await);

        // The person, after the refusal.
        crate::config::with_config_overrides(
            model.settings.clone(),
            scheduler.accept_public_model(&id),
        )
        .await
        .unwrap();
        drop(scheduler);
        let restarted = open().await;
        let job = restarted.list_scheduled_jobs().await.remove(0);
        assert_eq!(job.accepted_public_model, Some(true), "{label}");
        assert_eq!(job.max_runs, None);
        for _ in 0..2 {
            let before = model.requests().await;
            let result = run(job.clone(), &model.settings).await;
            assert!(result.is_ok(), "{label}: {result:?}");
            assert!(
                model.requests().await > before,
                "{label}: no model was asked"
            );
        }
        // An older program writes the row again without the decision: refused.
        let mut row = serde_json::to_value(&job).unwrap();
        row.as_object_mut().unwrap().remove("accepted_public_model");
        let older: ScheduledJob = serde_json::from_value(row).unwrap();
        assert_eq!(older.accepted_public_model, None);
        assert_eq!(
            refusal(&run(older, &model.settings).await),
            Some(REFUSED),
            "{label}"
        );
    }
}

/// The person who resumes a schedule, or saves it to change its time, before any run of
/// it was refused has been told nothing and has decided nothing. The next run is
/// refused, and the press after that is the decision.
#[tokio::test(flavor = "current_thread")]
async fn a_press_before_a_run_was_refused_decides_nothing() {
    let model = DefaultModel::public().await;
    for (label, maker, armed, earlier) in private_work() {
        for resume in [true, false] {
            let label = format!("{label}, resume {resume}");
            let mut fixture = Fixture::new(maker, armed, earlier).await;
            fixture.job.paused = resume;
            for job in fixture.pressed_by_the_person(&model.settings).await {
                assert_eq!(job.accepted_public_model, None, "{label}");
                fixture.job = job;
            }
            let sent = model.requests().await;
            let refused = fixture.run(&model.settings).await;
            assert_eq!(refusal(&refused), Some(REFUSED), "{label}: {refused:?}");
            assert_eq!(model.requests().await, sent, "{label}: something was sent");
            assert!(fixture.chats_started().await.is_empty(), "{label}");

            fixture.job = after_the_run(fixture.job, &refused);
            fixture.job.paused = resume;
            fs::remove_file(fixture.dir.path().join("schedule.json")).unwrap();
            for job in fixture.pressed_by_the_person(&model.settings).await {
                assert_eq!(job.accepted_public_model, Some(true), "{label}");
                assert_eq!(job.last_error, None, "{label}");
                fixture.job = job;
            }
            let result = fixture.run(&model.settings).await;
            assert!(result.is_ok(), "{label}: {result:?}");
        }
    }
}

/// A refusal on a private default says nothing about a public model. When the person then
/// makes a public model the default and presses, that press only takes the old reason
/// back. The next run is refused with the reason that is true now, and the press after
/// that one is the decision.
#[tokio::test(flavor = "current_thread")]
async fn a_press_after_another_refusal_does_not_decide_about_a_public_model() {
    let private = DefaultModel::private().await;
    let public = DefaultModel::public().await;
    for (maker, armed, earlier, told) in [
        (Maker::Deleted, None, Some(true), SCHEDULED_RUN_CREATOR_GONE),
        (
            Maker::Deleted,
            Some(false),
            Some(true),
            SCHEDULED_RUN_NEEDS_PRIVATE_REACH,
        ),
        (
            Maker::NoModel { private: true },
            None,
            None,
            SCHEDULED_RUN_CREATOR_GONE,
        ),
        (
            Maker::NoModel { private: true },
            Some(false),
            None,
            SCHEDULED_RUN_NEEDS_PRIVATE_REACH,
        ),
    ] {
        for resume in [true, false] {
            let label = format!("{maker:?}, {armed:?}, resume {resume}");
            let mut fixture = Fixture::new(maker, armed, earlier).await;
            let refused = fixture.run(&private.settings).await;
            assert_eq!(refusal(&refused), Some(told), "{label}: {refused:?}");
            fixture.job = after_the_run(fixture.job, &refused);
            fixture.job.paused = resume;

            // The default is a public model from here on. The first press.
            for job in fixture.pressed_by_the_person(&public.settings).await {
                assert_eq!(job.accepted_public_model, None, "{label}");
                assert_eq!(job.last_error, None, "{label}");
                fixture.job = job;
            }
            let sent = public.requests().await;
            let refused = fixture.run(&public.settings).await;
            assert_eq!(refusal(&refused), Some(REFUSED), "{label}: {refused:?}");
            assert_eq!(public.requests().await, sent, "{label}: something was sent");
            assert!(fixture.chats_started().await.is_empty(), "{label}");

            // The second press, now that the reason was given.
            fixture.job = after_the_run(fixture.job, &refused);
            fixture.job.paused = resume;
            fs::remove_file(fixture.dir.path().join("schedule.json")).unwrap();
            for job in fixture.pressed_by_the_person(&public.settings).await {
                assert_eq!(job.accepted_public_model, Some(true), "{label}");
                assert_eq!(job.last_error, None, "{label}");
                fixture.job = job;
            }
            let result = fixture.run(&public.settings).await;
            assert!(result.is_ok(), "{label}: {result:?}");
            assert!(
                public.requests().await > sent,
                "{label}: its model was never asked"
            );
            assert_eq!(fixture.chats_started().await.len(), 1, "{label}");
        }
    }
}

/// The reason a run was refused stays on the schedule until the press that answers it:
/// a new time, a change another process makes to the file, and a restart keep it. A
/// later run that fails for another reason replaces it, and then the page does not ask
/// for a press and a press decides nothing. The next refused run asks again.
#[tokio::test]
async fn a_refusal_is_kept_until_the_press_that_answers_it() {
    let fixture = Fixture::new(Maker::PrivateOnAPublicModel, Some(true), None).await;
    let id = fixture.job.id.clone();
    let file = fixture.dir.path().join("schedule.json");
    let open = || async {
        Scheduler::new(file.clone(), Arc::new(SessionManager::instance()))
            .await
            .unwrap()
    };
    let stored = || -> ScheduledJob {
        serde_json::from_str::<Vec<ScheduledJob>>(&fs::read_to_string(&file).unwrap())
            .unwrap()
            .remove(0)
    };
    let daemon = open().await;
    daemon
        .add_scheduled_job(fixture.job.clone(), false)
        .await
        .unwrap();
    assert!(daemon.run_now(&id).await.is_err());
    assert_eq!(stored().last_error.as_deref(), Some(REFUSED));

    // Another reason takes its place, and that reason is not one a press answers.
    let away = fixture.dir.path().join("away.yaml");
    fs::rename(&fixture.job.source, &away).unwrap();
    assert!(daemon.run_now(&id).await.is_err());
    let other = stored().last_error;
    assert!(other.is_some() && other.as_deref() != Some(REFUSED));
    daemon.accept_public_model(&id).await.unwrap();
    assert_eq!(stored().last_error, other);
    assert_eq!(stored().accepted_public_model, None);
    fs::rename(&away, &fixture.job.source).unwrap();

    // A run another process started, a new time, here and there, and a restart.
    assert!(open().await.run_now(&id).await.is_err());
    daemon
        .update_schedule(&id, "0 0 0 2 1 *".to_string())
        .await
        .unwrap();
    let other_process = open().await;
    other_process
        .update_schedule(&id, "0 0 0 3 1 *".to_string())
        .await
        .unwrap();
    daemon.sync_with_file().await.unwrap();
    for scheduler in [&daemon, &open().await] {
        let job = scheduler.list_scheduled_jobs().await.remove(0);
        assert_eq!(job.cron, "0 0 0 3 1 *");
        assert_eq!(job.last_error.as_deref(), Some(REFUSED));
    }

    daemon.accept_public_model(&id).await.unwrap();
    assert_eq!(stored().accepted_public_model, Some(true));
    assert_eq!(stored().last_error, None);
}

/// An address on this machine that counts what connects to it and never answers.
/// Not the institution's gateway, so a model saved there is public.
struct SavedAddress(std::net::TcpListener);

impl SavedAddress {
    fn new() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        Self(listener)
    }

    fn url(&self) -> String {
        format!("https://{}", self.0.local_addr().unwrap())
    }

    fn connections(&self) -> usize {
        std::iter::from_fn(|| self.0.accept().ok()).count()
    }
}

/// A schedule made in a private chat whose own Versa model was saved at `endpoint`,
/// which is where its runs send, whatever address is configured now.
async fn made_in_a_chat_saved_at(endpoint: &str) -> Fixture {
    use crate::providers::provider_binding::{
        ProviderRestoreBinding, SecretFreeEndpoint, VersaAzureCredentialSource,
    };
    let (name, route) = crate::providers::versa_azure::VERSA_AZURE_DEPLOYMENTS[0];
    let model = crate::providers::persisted_model_config_from_binding(
        "versa_azure",
        ProviderRestoreBinding::VersaAzure {
            model: crate::model::ModelConfig::new(name).unwrap(),
            endpoint: SecretFreeEndpoint::new(endpoint.to_string()).unwrap(),
            deployment: route.to_string(),
            api_version: "2025-01-01-preview".to_string(),
            // No key to read, so a run on a task of its own can build it.
            credential_source: VersaAzureCredentialSource::AzureCli,
        },
    )
    .unwrap();
    let id = chat("a private chat with a saved address", None, true).await;
    SessionManager::instance()
        .update(&id)
        .provider_name("versa_azure")
        .model_config(model)
        .apply()
        .await
        .unwrap();
    let mut fixture = Fixture::new(Maker::Nobody, Some(true), None).await;
    fixture.job.creator_session_id = Some(id);
    fixture
}

/// The configured addresses a saved one has to win over: the provider's own, which is
/// private, and another, which is public.
fn configured_addresses() -> [HashMap<String, String>; 2] {
    [
        HashMap::new(),
        settings(&[("VERSA_AZURE_ENDPOINT", "https://configured.invalid/general")]),
    ]
}

/// Only the built model knows the address a chat saved, so a run whose saved address
/// is public is refused after its model is built and before anything is sent. The
/// person's decision is recorded from that refusal, and the next run goes ahead.
#[tokio::test(flavor = "current_thread")]
async fn private_work_saved_at_a_public_address_waits_for_the_persons_decision() {
    for configured in configured_addresses() {
        let saved = SavedAddress::new();
        let fixture = made_in_a_chat_saved_at(&saved.url()).await;
        let id = fixture.job.id.clone();
        assert_eq!(fixture.preflight(&configured, true).await, None);
        let result = fixture.run(&configured).await;
        assert_eq!(
            refusal(&result),
            Some(REFUSED),
            "{configured:?}: {result:?}"
        );

        let file = fixture.dir.path().join("schedule.json");
        let scheduler = Scheduler::new(file.clone(), Arc::new(SessionManager::instance()))
            .await
            .unwrap();
        let stored = || -> ScheduledJob {
            serde_json::from_str::<Vec<ScheduledJob>>(&fs::read_to_string(&file).unwrap())
                .unwrap()
                .remove(0)
        };
        let accept = || {
            crate::config::with_config_overrides(
                configured.clone(),
                scheduler.accept_public_model(&id),
            )
        };
        scheduler
            .add_scheduled_job(fixture.job.clone(), false)
            .await
            .unwrap();
        accept().await.unwrap();
        assert_eq!(
            stored().accepted_public_model,
            None,
            "{configured:?}: nothing had been refused, so there was nothing to decide"
        );

        let pressed = scheduler.run_now(&id).await;
        assert!(
            pressed
                .as_ref()
                .is_err_and(|error| error.to_string().contains(REFUSED)),
            "{configured:?}: {pressed:?}"
        );
        assert_eq!(stored().last_error.as_deref(), Some(REFUSED));
        assert_eq!(saved.connections(), 0, "{configured:?}: something was sent");
        assert!(fixture.chats_started().await.is_empty(), "{configured:?}");

        accept().await.unwrap();
        assert_eq!(
            stored().accepted_public_model,
            Some(true),
            "{configured:?}: the person's decision was not recorded"
        );
        let fixture = fixture.stopping_at_setup();
        let error = format!(
            "{:#}",
            run(stored(), &configured)
                .await
                .expect_err("the skill is missing")
        );
        assert!(error.contains(MISSING_SKILL), "{configured:?}: {error}");
        drop(fixture.dir);
    }
}

/// The other way round: a saved address that is private runs, although the address
/// configured now is public.
#[tokio::test(flavor = "current_thread")]
async fn private_work_saved_at_a_private_address_is_not_refused_for_the_configured_one() {
    for configured in configured_addresses() {
        let fixture = made_in_a_chat_saved_at(crate::providers::versa_azure::VERSA_AZURE_ENDPOINT)
            .await
            .stopping_at_setup();
        assert_eq!(fixture.preflight(&configured, true).await, None);
        let error = format!(
            "{:#}",
            fixture
                .run(&configured)
                .await
                .expect_err("the skill is missing")
        );
        assert!(error.contains(MISSING_SKILL), "{configured:?}: {error}");
    }
}

/// A schedule file saved before any of these records existed still loads, and what
/// it holds says where the schedule came from.
#[tokio::test(flavor = "current_thread")]
async fn an_older_schedule_file_loads_and_is_held_to_the_same_rule() {
    let model = DefaultModel::public().await;
    for (earlier, want) in [(Some(true), Some(REFUSED)), (None, None)] {
        let fixture = Fixture::new(Maker::Deleted, None, earlier)
            .await
            .stopping_at_setup();
        let file = fixture.dir.path().join("schedule.json");
        fs::write(
            &file,
            serde_json::json!([{
                "id": fixture.job.id,
                "source": fixture.job.source,
                "cron": "0 0 0 1 1 *",
                "last_run": null,
                "creator_session_id": fixture.job.creator_session_id,
            }])
            .to_string(),
        )
        .unwrap();
        let scheduler = Scheduler::new(file, Arc::new(SessionManager::instance()))
            .await
            .unwrap();
        let job = scheduler.list_scheduled_jobs().await.remove(0);
        assert_eq!(job.armed_with_private_reach, None);
        assert_eq!(job.accepted_public_model, None);
        assert_eq!(refusal(&run(job, &model.settings).await), want);
    }
}

/// Resuming or saving a public schedule whose chat is gone leaves it a public
/// schedule. The record of who armed it is what says such a schedule came from a
/// private chat, so on a public model it is not written, and the next run goes. On a
/// private model a run needs the record, and it is written as before.
#[tokio::test(flavor = "current_thread")]
async fn resuming_a_public_schedule_whose_chat_is_gone_does_not_stop_its_runs() {
    let public = DefaultModel::public().await;
    let private = DefaultModel::private().await;
    for maker in [Maker::Deleted, Maker::NoModel { private: false }] {
        for (model, recorded) in [(&public, None), (&private, Some(true))] {
            for resume in [true, false] {
                let mut fixture = Fixture::new(maker, None, None).await;
                fixture.job.paused = resume;
                let file = fixture.dir.path().join("schedule.json");
                let scheduler = Scheduler::new(file.clone(), Arc::new(SessionManager::instance()))
                    .await
                    .unwrap();
                scheduler
                    .add_scheduled_job(fixture.job.clone(), false)
                    .await
                    .unwrap();
                let id = fixture.job.id.clone();
                crate::config::with_config_overrides(model.settings.clone(), async {
                    if resume {
                        scheduler.unpause_schedule_armed(&id, Some(true)).await
                    } else {
                        let cron = fixture.job.cron.clone();
                        scheduler.update_schedule_armed(&id, cron, Some(true)).await
                    }
                })
                .await
                .unwrap();
                let held = scheduler.list_scheduled_jobs().await.remove(0);
                let stored =
                    serde_json::from_str::<Vec<ScheduledJob>>(&fs::read_to_string(&file).unwrap())
                        .unwrap()
                        .remove(0);
                for job in [held, stored] {
                    let label = format!("{maker:?}, resume {resume}: {job:?}");
                    assert!(!job.paused, "{label}");
                    assert_eq!(job.armed_with_private_reach, recorded, "{label}");
                    // The private fixture answers no prompt, so what is asked there is
                    // only that the run was not refused.
                    let result = run(job, &model.settings).await;
                    assert_eq!(refusal(&result), None, "{label}");
                    if recorded.is_none() {
                        assert!(result.is_ok(), "{label}: {result:?}");
                    }
                }
            }
        }
    }
}

/// A resume or a save that is not the person's own decision still records its standing
/// for private work, although the default model is public. The chat or the run that says
/// where the schedule came from can be deleted later, and then only the record says it.
#[tokio::test(flavor = "current_thread")]
async fn resuming_private_work_on_a_public_default_keeps_the_record_of_its_origin() {
    let model = DefaultModel::public().await;
    let sessions = SessionManager::instance();
    for (maker, earlier) in [
        (Maker::Deleted, Some(true)),
        (Maker::NoModel { private: true }, None),
    ] {
        for resume in [true, false] {
            let label = format!("{maker:?}, earlier run {earlier:?}, resume {resume}");
            let mut fixture = Fixture::new(maker, None, earlier).await;
            fixture.job.paused = resume;
            let [held, stored] = fixture.resumed(&model.settings).await;

            // What says the schedule belongs to private work is deleted afterwards.
            if let Maker::NoModel { .. } = maker {
                let creator = fixture.job.creator_session_id.as_deref().unwrap();
                sessions.delete_session(creator).await.unwrap();
            }
            for run in sessions
                .list_sessions_by_types_including_empty(&[SessionType::Scheduled])
                .await
                .unwrap()
            {
                if run.schedule_id.as_ref() == Some(&fixture.job.id) {
                    sessions.delete_session(&run.id).await.unwrap();
                }
            }

            for job in [held, stored] {
                assert!(!job.paused, "{label}");
                assert_eq!(job.armed_with_private_reach, Some(true), "{label}");
                assert_eq!(job.accepted_public_model, None, "{label}");
                let result = run(job, &model.settings).await;
                assert_eq!(refusal(&result), Some(REFUSED), "{label}: {result:?}");
            }
            assert!(fixture.chats_started().await.is_empty(), "{label}");
        }
    }
    assert_eq!(model.requests().await, 0, "something was sent");
}

/// The person's resume or save lets a refused public schedule run when its default
/// model is public but its provider is private by name. The refusal goes by the name,
/// before a provider is built, so what the press records has to answer that refusal.
#[tokio::test(flavor = "current_thread")]
async fn the_person_clears_a_schedule_refused_for_its_providers_name() {
    for (label, model) in DefaultModel::private_by_name_only().await {
        for (maker, armed, want) in [
            (Maker::Deleted, None, SCHEDULED_RUN_CREATOR_GONE),
            (
                Maker::Deleted,
                Some(false),
                SCHEDULED_RUN_NEEDS_PRIVATE_REACH,
            ),
            (
                Maker::NoModel { private: false },
                None,
                SCHEDULED_RUN_CREATOR_GONE,
            ),
        ] {
            for resume in [true, false] {
                let label = format!("{label}, {maker:?}, {armed:?}, resume {resume}");
                let mut fixture = Fixture::new(maker, armed, None).await.stopping_at_setup();
                fixture.job.paused = resume;
                assert_eq!(
                    fixture.preflight(&model.settings, true).await,
                    Some(want),
                    "{label}"
                );
                let sent = model.requests().await;
                let refused = fixture.run(&model.settings).await;
                assert_eq!(refusal(&refused), Some(want), "{label}: {refused:?}");
                assert_eq!(model.requests().await, sent, "{label}: something was sent");
                assert!(fixture.chats_started().await.is_empty(), "{label}");
                fixture.job = after_the_run(fixture.job, &refused);

                for job in fixture.pressed_by_the_person(&model.settings).await {
                    fixture.job = job;
                    assert_eq!(
                        fixture.preflight(&model.settings, true).await,
                        None,
                        "{label}"
                    );
                    let result = fixture.run(&model.settings).await;
                    assert_eq!(refusal(&result), None, "{label}: {result:?}");
                    let error = format!("{:#}", result.expect_err("the skill is missing"));
                    // Windows does not connect to the address the second model uses, so
                    // there the run stops at its provider, after both privacy checks.
                    if cfg!(unix) {
                        assert!(error.contains(MISSING_SKILL), "{label}: {error}");
                    }
                }
            }
        }
    }
}

/// A refusal says to resume the schedule or save it again. Once the person has, it is
/// taken off the schedule: the next run may be a day away, and until then the page would
/// still ask for what was just done. Any other failure stays, and so does a refusal when
/// someone else resumes the schedule or saves it.
#[tokio::test(flavor = "current_thread")]
async fn the_persons_press_takes_back_the_refusal_it_answers() {
    let public = DefaultModel::public().await;
    let private = DefaultModel::private().await;
    let [(_, by_name_only), _] = DefaultModel::private_by_name_only().await;
    for (model, armed, want) in [
        (&public, Some(true), SCHEDULED_RUN_PRIVATE_WORK),
        (&private, None, SCHEDULED_RUN_CREATOR_GONE),
        (&private, Some(false), SCHEDULED_RUN_NEEDS_PRIVATE_REACH),
        (&by_name_only, None, SCHEDULED_RUN_CREATOR_GONE),
    ] {
        for resume in [true, false] {
            let label = format!("{armed:?}, resume {resume}: {want}");
            let mut fixture = Fixture::new(Maker::Deleted, armed, None).await;
            fixture.job.paused = resume;
            let refused = fixture.run(&model.settings).await;
            assert_eq!(refusal(&refused), Some(want), "{label}");
            fixture.job.last_error = Some(want.to_string());
            for job in fixture.pressed_by_the_person(&model.settings).await {
                assert_eq!(job.last_error, None, "{label}");
            }
            fs::remove_file(fixture.dir.path().join("schedule.json")).unwrap();
            fixture.job.last_error = Some("the provider did not answer".to_string());
            for job in fixture.pressed_by_the_person(&model.settings).await {
                assert_eq!(job.last_error, fixture.job.last_error, "{label}");
                assert_eq!(job.accepted_public_model, None, "{label}");
            }
        }
    }

    // Anyone else's resume or save leaves private work refused on a public model.
    let mut fixture = Fixture::new(Maker::Deleted, Some(true), None).await;
    fixture.job.last_error = Some(REFUSED.to_string());
    for job in fixture.resumed(&public.settings).await {
        assert_eq!(job.last_error.as_deref(), Some(REFUSED));
    }
}

/// The other way round: a provider the person added is public by name, and private when
/// its address is this machine. Its runs need the record, so the press writes it.
///
/// In a process of its own: it saves a provider file.
#[test]
fn the_person_clears_a_schedule_on_a_private_model_of_their_own() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        const NAME: &str = "custom_private_origin";
        let mut model = DefaultModel::private().await;
        let folder = crate::config::declarative_providers::custom_providers_dir();
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join(format!("{NAME}.json")),
            serde_json::json!({
                "name": NAME,
                "engine": "ollama",
                "display_name": NAME,
                "api_key_env": "CUSTOM_FIXTURE_KEY",
                "base_url": model.server.uri(),
                "models": [],
            })
            .to_string(),
        )
        .unwrap();
        model.set("BIOROUTER_PROVIDER", NAME);
        assert_eq!(
            crate::workflow::privacy::declared_provider_tier(NAME).await,
            crate::privacy::ProviderTier::Public,
            "precondition: public by name"
        );

        for resume in [true, false] {
            let mut fixture = Fixture::new(Maker::Deleted, None, None)
                .await
                .stopping_at_setup();
            fixture.job.paused = resume;
            let refused = fixture.run(&model.settings).await;
            assert_eq!(
                refusal(&refused),
                Some(SCHEDULED_RUN_CREATOR_GONE),
                "{refused:?}"
            );
            for job in fixture.pressed_by_the_person(&model.settings).await {
                assert_eq!(job.accepted_public_model, None, "resume {resume}");
                let error = format!(
                    "{:#}",
                    run(job, &model.settings)
                        .await
                        .expect_err("the skill is missing")
                );
                assert!(error.contains(MISSING_SKILL), "resume {resume}: {error}");
            }
        }
    });
}
