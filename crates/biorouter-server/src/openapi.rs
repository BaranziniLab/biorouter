use biorouter::agents::extension::Envs;
use biorouter::agents::extension::ToolInfo;
use biorouter::agents::ExtensionConfig;
use biorouter::agents::PersistedMessage;
use biorouter::agents::ReasoningEffort;
use biorouter::config::permission::PermissionLevel;
use biorouter::config::ExtensionEntry;
use biorouter::conversation::Conversation;
use biorouter::model::ModelConfig;
use biorouter::permission::permission_confirmation::PrincipalType;
use biorouter::privacy::{ProviderTier, SessionClassification};
use biorouter::providers::base::{ConfigKey, ModelInfo, ProviderMetadata, ProviderType};
use biorouter::session::{
    ActivityWindow, DailyActivity, ModelUsageRow, Session, SessionInsights, SessionType,
    SystemInfo, UsageChatKind, UsageGroup, UsageReportChat, UsageReportRow, UsageSummary,
    UsageTotals,
};
use rmcp::model::{
    Annotations, Content, EmbeddedResource, Icon, ImageContent, JsonObject, RawAudioContent,
    RawEmbeddedResource, RawImageContent, RawResource, RawTextContent, ResourceContents, Role,
    TextContent, Tool, ToolAnnotations,
};
use utoipa::{OpenApi, ToSchema};

use biorouter::config::declarative_providers::{
    DeclarativeProviderConfig, LoadedProvider, ProviderEngine,
};
use biorouter::conversation::message::{
    ActionRequired, ActionRequiredData, CrewSignInTarget, CrewStepRequest, CrewVaultAction,
    FrontendToolRequest, Message, MessageContent, MessageMetadata, MessageProvenance,
    ModelInstallTarget, ModelSignInAgent, ModelStepRequest, ProvenanceKind, ProviderCardLine,
    RedactedThinkingContent, SecretDestination, SecretFieldHint, SecretFieldKind, SecretKeyRequest,
    SystemNotificationContent, SystemNotificationType, ThinkingContent, TokenState,
    ToolConfirmationRequest, ToolRequest, ToolResponse,
};
use biorouter::conversation::tool_preview::{ToolPreview, ToolPreviewLine, ToolPreviewLineKind};
use biorouter::permission::tool_risk::ToolRisk;

use crate::routes::reply::{MessageEvent, TurnErrorScope};
use crate::routes::workflow_utils::WorkflowManifest;
use utoipa::openapi::schema::{
    AdditionalProperties, AnyOfBuilder, ArrayBuilder, ObjectBuilder, OneOfBuilder, Schema,
    SchemaFormat, SchemaType,
};
use utoipa::openapi::{AllOfBuilder, Ref, RefOr};

macro_rules! derive_utoipa {
    ($inner_type:ident as $schema_name:ident) => {
        struct $schema_name {}

        impl<'__s> ToSchema<'__s> for $schema_name {
            fn schema() -> (&'__s str, utoipa::openapi::RefOr<utoipa::openapi::Schema>) {
                let settings = rmcp::schemars::generate::SchemaSettings::openapi3();
                let generator = settings.into_generator();
                let schema = generator.into_root_schema_for::<$inner_type>();
                let schema = convert_schemars_to_utoipa(schema);
                (stringify!($inner_type), schema)
            }

            fn aliases() -> Vec<(&'__s str, utoipa::openapi::schema::Schema)> {
                Vec::new()
            }
        }
    };
}

fn convert_schemars_to_utoipa(schema: rmcp::schemars::Schema) -> RefOr<Schema> {
    if let Some(true) = schema.as_bool() {
        return RefOr::T(Schema::Object(ObjectBuilder::new().build()));
    }

    if let Some(false) = schema.as_bool() {
        return RefOr::T(Schema::Object(ObjectBuilder::new().build()));
    }

    if let Some(obj) = schema.as_object() {
        return convert_json_object_to_utoipa(obj);
    }

    RefOr::T(Schema::Object(ObjectBuilder::new().build()))
}

fn convert_json_object_to_utoipa(
    obj: &serde_json::Map<String, serde_json::Value>,
) -> RefOr<Schema> {
    use serde_json::Value;

    if let Some(Value::String(reference)) = obj.get("$ref") {
        return RefOr::Ref(Ref::new(reference.clone()));
    }

    if let Some(Value::Array(one_of)) = obj.get("oneOf") {
        let mut builder = OneOfBuilder::new();
        for item in one_of {
            if let Ok(schema) = rmcp::schemars::Schema::try_from(item.clone()) {
                builder = builder.item(convert_schemars_to_utoipa(schema));
            }
        }
        return RefOr::T(Schema::OneOf(builder.build()));
    }

    if let Some(Value::Array(all_of)) = obj.get("allOf") {
        let mut builder = AllOfBuilder::new();
        for item in all_of {
            if let Ok(schema) = rmcp::schemars::Schema::try_from(item.clone()) {
                builder = builder.item(convert_schemars_to_utoipa(schema));
            }
        }
        return RefOr::T(Schema::AllOf(builder.build()));
    }

    if let Some(Value::Array(any_of)) = obj.get("anyOf") {
        let mut builder = AnyOfBuilder::new();
        for item in any_of {
            if let Ok(schema) = rmcp::schemars::Schema::try_from(item.clone()) {
                builder = builder.item(convert_schemars_to_utoipa(schema));
            }
        }
        return RefOr::T(Schema::AnyOf(builder.build()));
    }

    match obj.get("type") {
        Some(Value::String(type_str)) => convert_typed_schema(type_str, obj),
        Some(Value::Array(types)) => {
            let mut builder = AnyOfBuilder::new();
            for type_val in types {
                if let Value::String(type_str) = type_val {
                    builder = builder.item(convert_typed_schema(type_str, obj));
                }
            }
            RefOr::T(Schema::AnyOf(builder.build()))
        }
        None => RefOr::T(Schema::Object(ObjectBuilder::new().build())),
        _ => RefOr::T(Schema::Object(ObjectBuilder::new().build())),
    }
}

#[allow(clippy::too_many_lines)]
fn convert_typed_schema(
    type_str: &str,
    obj: &serde_json::Map<String, serde_json::Value>,
) -> RefOr<Schema> {
    use serde_json::Value;

    match type_str {
        "object" => {
            let mut object_builder = ObjectBuilder::new();

            if let Some(Value::Object(properties)) = obj.get("properties") {
                for (name, prop_value) in properties {
                    if let Ok(prop_schema) = rmcp::schemars::Schema::try_from(prop_value.clone()) {
                        let prop = convert_schemars_to_utoipa(prop_schema);
                        object_builder = object_builder.property(name, prop);
                    }
                }
            }

            if let Some(Value::Array(required)) = obj.get("required") {
                for req in required {
                    if let Value::String(field_name) = req {
                        object_builder = object_builder.required(field_name);
                    }
                }
            }

            if let Some(additional) = obj.get("additionalProperties") {
                match additional {
                    Value::Bool(false) => {
                        object_builder = object_builder
                            .additional_properties(Some(AdditionalProperties::FreeForm(false)));
                    }
                    Value::Bool(true) => {
                        object_builder = object_builder
                            .additional_properties(Some(AdditionalProperties::FreeForm(true)));
                    }
                    _ => {
                        if let Ok(schema) = rmcp::schemars::Schema::try_from(additional.clone()) {
                            let schema = convert_schemars_to_utoipa(schema);
                            object_builder = object_builder
                                .additional_properties(Some(AdditionalProperties::RefOr(schema)));
                        }
                    }
                }
            }

            RefOr::T(Schema::Object(object_builder.build()))
        }
        "array" => {
            let mut array_builder = ArrayBuilder::new();

            if let Some(items) = obj.get("items") {
                match items {
                    Value::Object(_) | Value::Bool(_) => {
                        if let Ok(item_schema) = rmcp::schemars::Schema::try_from(items.clone()) {
                            let item_schema = convert_schemars_to_utoipa(item_schema);
                            array_builder = array_builder.items(item_schema);
                        }
                    }
                    Value::Array(item_schemas) => {
                        let mut any_of = AnyOfBuilder::new();
                        for item in item_schemas {
                            if let Ok(schema) = rmcp::schemars::Schema::try_from(item.clone()) {
                                any_of = any_of.item(convert_schemars_to_utoipa(schema));
                            }
                        }
                        let any_of_schema = RefOr::T(Schema::AnyOf(any_of.build()));
                        array_builder = array_builder.items(any_of_schema);
                    }
                    _ => {}
                }
            }

            if let Some(Value::Number(min_items)) = obj.get("minItems") {
                if let Some(min) = min_items.as_u64() {
                    array_builder = array_builder.min_items(Some(min as usize));
                }
            }
            if let Some(Value::Number(max_items)) = obj.get("maxItems") {
                if let Some(max) = max_items.as_u64() {
                    array_builder = array_builder.max_items(Some(max as usize));
                }
            }

            RefOr::T(Schema::Array(array_builder.build()))
        }
        "string" => {
            let mut object_builder = ObjectBuilder::new().schema_type(SchemaType::String);

            if let Some(Value::Number(min_length)) = obj.get("minLength") {
                if let Some(min) = min_length.as_u64() {
                    object_builder = object_builder.min_length(Some(min as usize));
                }
            }
            if let Some(Value::Number(max_length)) = obj.get("maxLength") {
                if let Some(max) = max_length.as_u64() {
                    object_builder = object_builder.max_length(Some(max as usize));
                }
            }
            if let Some(Value::String(pattern)) = obj.get("pattern") {
                object_builder = object_builder.pattern(Some(pattern.clone()));
            }
            if let Some(Value::String(format)) = obj.get("format") {
                object_builder = object_builder.format(Some(SchemaFormat::Custom(format.clone())));
            }

            RefOr::T(Schema::Object(object_builder.build()))
        }
        "number" => {
            let mut object_builder = ObjectBuilder::new().schema_type(SchemaType::Number);

            if let Some(Value::Number(minimum)) = obj.get("minimum") {
                if let Some(min) = minimum.as_f64() {
                    object_builder = object_builder.minimum(Some(min));
                }
            }
            if let Some(Value::Number(maximum)) = obj.get("maximum") {
                if let Some(max) = maximum.as_f64() {
                    object_builder = object_builder.maximum(Some(max));
                }
            }
            if let Some(Value::Number(exclusive_minimum)) = obj.get("exclusiveMinimum") {
                if let Some(min) = exclusive_minimum.as_f64() {
                    object_builder = object_builder.exclusive_minimum(Some(min));
                }
            }
            if let Some(Value::Number(exclusive_maximum)) = obj.get("exclusiveMaximum") {
                if let Some(max) = exclusive_maximum.as_f64() {
                    object_builder = object_builder.exclusive_maximum(Some(max));
                }
            }
            if let Some(Value::Number(multiple_of)) = obj.get("multipleOf") {
                if let Some(mult) = multiple_of.as_f64() {
                    object_builder = object_builder.multiple_of(Some(mult));
                }
            }

            RefOr::T(Schema::Object(object_builder.build()))
        }
        "integer" => {
            let mut object_builder = ObjectBuilder::new().schema_type(SchemaType::Integer);

            if let Some(Value::Number(minimum)) = obj.get("minimum") {
                if let Some(min) = minimum.as_f64() {
                    object_builder = object_builder.minimum(Some(min));
                }
            }
            if let Some(Value::Number(maximum)) = obj.get("maximum") {
                if let Some(max) = maximum.as_f64() {
                    object_builder = object_builder.maximum(Some(max));
                }
            }
            if let Some(Value::Number(exclusive_minimum)) = obj.get("exclusiveMinimum") {
                if let Some(min) = exclusive_minimum.as_f64() {
                    object_builder = object_builder.exclusive_minimum(Some(min));
                }
            }
            if let Some(Value::Number(exclusive_maximum)) = obj.get("exclusiveMaximum") {
                if let Some(max) = exclusive_maximum.as_f64() {
                    object_builder = object_builder.exclusive_maximum(Some(max));
                }
            }
            if let Some(Value::Number(multiple_of)) = obj.get("multipleOf") {
                if let Some(mult) = multiple_of.as_f64() {
                    object_builder = object_builder.multiple_of(Some(mult));
                }
            }

            RefOr::T(Schema::Object(object_builder.build()))
        }
        "boolean" => RefOr::T(Schema::Object(
            ObjectBuilder::new()
                .schema_type(SchemaType::Boolean)
                .build(),
        )),
        "null" => RefOr::T(Schema::Object(
            ObjectBuilder::new().schema_type(SchemaType::String).build(),
        )),
        _ => RefOr::T(Schema::Object(ObjectBuilder::new().build())),
    }
}

derive_utoipa!(Role as RoleSchema);
derive_utoipa!(Content as ContentSchema);
derive_utoipa!(EmbeddedResource as EmbeddedResourceSchema);
derive_utoipa!(ImageContent as ImageContentSchema);
derive_utoipa!(TextContent as TextContentSchema);
derive_utoipa!(RawTextContent as RawTextContentSchema);
derive_utoipa!(RawImageContent as RawImageContentSchema);
derive_utoipa!(RawAudioContent as RawAudioContentSchema);
derive_utoipa!(RawEmbeddedResource as RawEmbeddedResourceSchema);
derive_utoipa!(RawResource as RawResourceSchema);
derive_utoipa!(Tool as ToolSchema);
derive_utoipa!(ToolAnnotations as ToolAnnotationsSchema);
derive_utoipa!(Annotations as AnnotationsSchema);
derive_utoipa!(ResourceContents as ResourceContentsSchema);
derive_utoipa!(JsonObject as JsonObjectSchema);
derive_utoipa!(Icon as IconSchema);

/// Define the `api_key` security scheme the routes name.
///
/// Routes have declared `security(("api_key" = []))` for as long as any of them
/// have declared security at all, but nothing ever defined the scheme — so every
/// such declaration was a dangling reference, and a generator reading the
/// document had nothing to honour. It is the daemon's `X-Secret-Key` header,
/// checked by `auth::check_token` (#63 review, finding 7).
struct ApiKeySecurity;

impl utoipa::Modify for ApiKeySecurity {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        use utoipa::openapi::security::{ApiKey, ApiKeyValue, SecurityScheme};
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "user_action",
            SecurityScheme::ApiKey(ApiKey::Header(ApiKeyValue::with_description(
                "X-User-Action",
                "Desktop person authorization. The Electron main process supplies this key.",
            ))),
        );
        components.add_security_scheme(
            "api_key",
            SecurityScheme::ApiKey(ApiKey::Header(ApiKeyValue::with_description(
                "X-Secret-Key",
                "The daemon's secret key. Biorouter's server is loopback-only and \
                 authenticates every route with this header except two: /status, and \
                 /tool_bridge/{nonce}, which is not part of this API at all. The bridge \
                 is an MCP endpoint a coding-agent child process calls, its path carries \
                 a single-turn capability nonce instead of a header (Codex sends no \
                 Authorization header), and it is deliberately absent from this spec \
                 because no Biorouter client should ever call it.",
            ))),
        );
    }
}

#[derive(OpenApi)]
#[openapi(
    modifiers(&ApiKeySecurity),
    paths(
        super::routes::a2ui::get_a2ui,
        super::routes::crew::list_connections,
        super::routes::crew::get_connection,
        super::routes::crew::try_now,
        super::routes::crew::prepare_device,
        super::routes::crew::save_connection,
        super::routes::crew::update_connection,
        super::routes::crew::remove_connection,
        super::routes::crew::connect,
        super::routes::crew::disconnect,
        super::routes::crew::authentication_plan,
        super::routes::crew::resolve,
        super::routes::crew::request,
        super::routes::crew::delete_workspace,
        super::routes::crew::start_run,
        super::routes::crew::list_runs,
        super::routes::crew::cancel_run,
        super::routes::crew::grant_session,
        super::routes::crew::host_start,
        super::routes::crew::host_start_state,
        super::routes::crew::host_start_cancel,
        super::routes::crew_setup::artifact,
        super::routes::crew_setup::jobs,
        super::routes::crew_setup::start,
        super::routes::crew_setup::status,
        super::routes::crew_setup::cancel,
        super::routes::crew_setup::authentication,
        super::routes::crew_setup::context_draft,
        super::routes::crew_observation::observe,
        super::routes::crew_authentication::prepare,
        super::routes::crew_authentication::cancel,
        super::routes::crew_authentication::terminal,
        super::routes::crew_authentication::from_invitation,
        super::routes::crew_authentication::invitation,
        super::routes::crew_authentication::join_status,
        super::routes::crew_authentication::join,
        super::routes::crew_authentication::rejoin,
        super::routes::crew_authentication::account_status,
        super::routes::crew_authentication::acknowledge_devices,
        super::routes::crew_transfers::register_file,
        super::routes::crew_transfers::confirm_file,
        super::routes::crew_transfers::discard_file,
        super::routes::crew_transfers::start,
        super::routes::crew_transfers::list,
        super::routes::crew_transfers::status,
        super::routes::crew_transfers::resume,
        super::routes::crew_transfers::pause,
        super::routes::crew_transfers::forget,
        super::routes::crew_transfers::preview,
        super::routes::crew_profile::credentials,
        super::routes::crew_profile::init,
        super::routes::crew_profile::unlock,
        super::routes::crew_profile::lock,
        super::routes::crew_profile::grants,
        super::routes::crew_profile::context,
        super::routes::crew_profile::revoke,
        super::routes::crew_profile::revoke_read,
        super::routes::crew_changes::crew_changes,
        super::routes::crew_host_keys::read_key,
        super::routes::crew_host_keys::trust_key,
        super::routes::status::status,
        super::routes::status::system_info,
        super::routes::status::diagnostics,
        super::routes::active_work::list_active_work,
        super::routes::active_work::cancel_active_work,
        super::routes::config_management::backup_config,
        super::routes::config_management::detect_provider,
        super::routes::config_management::get_detectable_providers,
        super::routes::config_management::recover_config,
        super::routes::config_management::validate_config,
        super::routes::config_management::init_config,
        super::routes::config_management::upsert_config,
        super::routes::config_management::remove_config,
        super::routes::config_management::read_config,
        super::routes::config_management::add_extension,
        super::routes::config_management::remove_extension,
        super::routes::config_management::get_extension_credentials,
        super::routes::config_management::purge_extension_credentials,
        super::routes::config_management::get_extensions,
        super::routes::config_management::read_all_config,
        super::routes::config_management::providers,
        super::routes::config_management::get_provider_models,
        super::routes::provider_profiles::list_provider_profiles,
        super::routes::provider_profiles::upsert_provider_profile,
        super::routes::provider_profiles::rename_provider_account,
        super::routes::provider_profiles::delete_provider_profile,
        super::routes::provider_profiles::sign_out_provider_account,
        super::routes::setup_fields::get_setup_fields,
        super::routes::config_management::get_slash_commands,
        super::routes::config_management::upsert_permissions,
        super::routes::config_management::create_custom_provider,
        super::routes::config_management::get_custom_provider,
        super::routes::config_management::update_custom_provider,
        super::routes::config_management::remove_custom_provider,
        super::routes::config_management::check_provider,
        super::routes::config_management::set_config_provider,
        super::routes::config_management::get_provider_setup_access,
        super::routes::config_management::get_pricing,
        super::routes::config_management::get_privacy_disclosure,
        super::routes::config_management::ack_privacy_disclosure,
        super::routes::agent::start_agent,
        super::routes::agent::resume_agent,
        super::routes::agent::stop_agent,
        super::routes::agent::restart_agent,
        super::routes::agent::update_working_dir,
        super::routes::agent::get_tools,
        super::routes::agent::get_callable_tool_count,
        super::routes::agent::read_resource,
        super::routes::agent::call_tool,
        super::routes::agent::update_from_session,
        super::routes::agent::agent_add_extension,
        super::routes::agent::agent_cross_affiliation_grant,
        super::routes::computer_use::status,
        super::routes::computer_use::setup,
        super::routes::computer_use::request_permissions,
        super::routes::computer_use::consent,
        super::routes::computer_use::revoke,
        super::routes::browser_use::status,
        super::routes::browser_use::consent,
        super::routes::browser_use::revoke,
        super::routes::agent::agent_remove_extension,
        super::routes::agent::update_agent_provider,
        super::routes::action_required::respond_to_elicitation,
        super::routes::action_required::confirm_tool_action,
        super::routes::folder_access::list_folder_access,
        super::routes::folder_access::revoke_folder_access,
        super::routes::action_required::submit_secrets,
        super::routes::action_required::dismiss_crew_step,
        super::routes::action_required::dismiss_model_step,
        super::routes::catalog::catalog_changes,
        super::routes::session_meta::session_changes,
        super::routes::catalog::catalog_revision,
        super::routes::marketplace::marketplace_credits,
        super::routes::icons::package_icons,
        super::routes::reply::reply,
        super::routes::reply::interrupt,
        super::routes::reply::cancel_turn,
        super::routes::reply::abandon_continuation_lease,
        super::routes::reply::recover_continuation,
        super::routes::session_events::observe_session_events,
        super::routes::session::list_sessions,
        super::routes::session::list_sidebar_sessions,
        super::routes::session::get_session,
        super::routes::session::get_session_insights,
        super::routes::session::get_session_activity,
        super::routes::session::get_session_usage,
        super::routes::session::update_session_name,
        super::routes::session::delete_session,
        super::routes::session::export_session,
        super::routes::session::import_session,
        super::routes::session::update_session_user_workflow_values,
        super::routes::session::edit_message,
        super::routes::session::diverge_session,
        super::routes::session::declassify_session,
        super::routes::session::get_session_extensions,
        super::routes::session::running_sessions,
        super::routes::session_subagents::get_session_subagents,
        super::routes::decisions::list_decision_models,
        super::routes::decisions::decide,
        super::routes::decisions::list_session_decisions,
        super::routes::decisions::get_session_decision_summary,
        super::routes::decisions::get_session_decision,
        super::routes::decisions::get_decision_settings,
        super::routes::decisions::put_decision_settings,
        super::routes::decisions::get_decision_chat,
        super::routes::decisions::put_decision_chat,
        // The person's controls over a phase's gate, and installing a local
        // decision model.
        super::routes::decisions::put_phase_gate,
        super::routes::decisions::delete_phase_gate,
        super::routes::decisions::decide_phase_gate,
        super::routes::decisions::get_decision_install,
        super::routes::decisions::post_decision_install,
        super::routes::usage::get_usage_report,
        super::routes::usage::get_usage_summary,
        super::routes::usage::put_usage_limits,
        super::routes::compaction::get_session_compaction,
        super::routes::compaction::put_session_compaction,
        super::routes::usage_limit::get_session_usage_limit,
        super::routes::usage_limit::put_session_usage_limit,
        super::routes::figures::set_figure_look,
        super::routes::settings::undo_setting_change,
        super::routes::settings::put_client_state,
        super::routes::reset::preview_reset,
        super::routes::reset::reset_app_data,
        super::routes::schedule::create_schedule,
        super::routes::schedule::list_schedules,
        super::routes::schedule::delete_schedule,
        super::routes::schedule::update_schedule,
        super::routes::schedule::run_now_handler,
        super::routes::schedule::pause_schedule,
        super::routes::schedule::unpause_schedule,
        super::routes::schedule::kill_running_job,
        super::routes::schedule::inspect_running_job,
        super::routes::schedule::sessions_handler,
        super::routes::workflow::create_workflow,
        super::routes::workflow::encode_workflow,
        super::routes::workflow::decode_workflow,
        super::routes::workflow::scan_workflow,
        super::routes::workflow::list_workflows,
        super::routes::workflow::delete_workflow,
        super::routes::workflow::schedule_workflow,
        super::routes::workflow::set_workflow_slash_command,
        super::routes::workflow::save_workflow,
        super::routes::workflow::parse_workflow,
        super::routes::workflow::workflow_to_yaml,
        super::routes::setup::start_openrouter_setup,
        super::routes::setup::start_tetrate_setup,
        super::routes::coding_agents::coding_agents_status,
        super::routes::coding_agents::coding_agent_accounts,
        super::routes::coding_agents::coding_agent_account_status,
        super::routes::coding_agents::coding_agent_catalog,
        super::routes::coding_agents::coding_agent_update,
        super::routes::llamacpp::llamacpp_status,
        super::routes::llamacpp::llamacpp_ensure,
        super::routes::llamacpp::llamacpp_warmup,
        super::routes::llamacpp::llamacpp_delete,
        super::routes::llamacpp::llamacpp_stop,
        super::routes::models::models_status,
        super::routes::models::start_checks,
        super::routes::models::check_job,
        super::routes::models::cancel_check_job,
        super::routes::ollama::ollama_recommended,
        super::routes::ollama::ollama_context_window,
        super::routes::ollama::ollama_status,
        super::routes::ollama::ollama_pull,
        super::routes::dictation::dictation_status,
        super::routes::dictation::create_dictation_stream,
        super::routes::dictation::append_dictation_audio,
        super::routes::dictation::finish_dictation_stream,
        super::routes::dictation::get_dictation_stream,
        super::routes::dictation::delete_dictation_stream,
        super::routes::dictation::install_dictation_model,
        super::routes::dictation::cancel_dictation_install,
        super::routes::dictation::delete_dictation_model,
        super::routes::dictation::select_dictation_model,
        super::routes::dictation::rescan_dictation_models,
        super::routes::dictation::bench_dictation_model,
        super::routes::dictation_history::list_dictation_history,
        super::routes::dictation_history::get_dictation_history_chat,
        super::routes::dictation_history::delete_dictation_history_entry,
        super::routes::dictation_history::delete_dictation_history_entries,
        super::routes::dictation_history::clear_dictation_history,
        super::routes::dictation_history::change_dictation_history_tier,
        super::routes::dictation_history::get_dictation_history_settings,
        super::routes::dictation_history::change_dictation_history_settings,
        super::routes::dictionary::list_dictionary_entries,
        super::routes::dictionary::add_dictionary_entry,
        super::routes::dictionary::edit_dictionary_entry,
        super::routes::dictionary::delete_dictionary_entry,
        super::routes::dictionary::change_dictionary_entry_tier,
        super::routes::dictionary::delete_dictionary_entries,
        super::routes::dictionary::keep_dictionary_entries,
        super::routes::dictionary::undo_agent_dictionary_add,
        super::routes::dictionary::accept_dictionary_suggestions,
        super::routes::dictionary::dismiss_dictionary_suggestions,
        super::routes::dictionary::get_dictionary_suggestion_scan,
        super::routes::dictionary::start_dictionary_suggestion_scan,
        super::routes::dictionary::stop_dictionary_suggestion_scan,
        super::routes::dictionary::import_dictionary,
        super::routes::dictionary::export_dictionary,
        super::routes::dictionary::post_dictionary_observations,
        super::routes::dictionary::get_dictionary_settings,
        super::routes::dictionary::change_dictionary_settings,
        super::routes::dictionary::activate_dictionary,
        super::routes::memory::memory_inventory,
        super::routes::memory::memory_delete_entry,
        super::routes::memory::memory_delete_category,
        super::routes::memory::review::list_review,
        super::routes::memory::review::approve_review,
        super::routes::memory::review::dismiss_review,
        super::routes::memory::review::revoke_review,
        super::routes::tunnel::start_tunnel,
        super::routes::tunnel::stop_tunnel,
        super::routes::tunnel::get_tunnel_status,
        super::routes::knowledge::list_bases,
        super::routes::knowledge::create_base,
        super::routes::knowledge::get_base,
        super::routes::knowledge::get_kb_tier,
        super::routes::knowledge::set_kb_tier,
        super::routes::knowledge::set_default_model,
        super::routes::knowledge::delete_base,
        super::routes::knowledge::get_graph,
        super::routes::knowledge::get_location,
        super::routes::knowledge::list_pages,
        super::routes::knowledge::read_page,
        super::routes::knowledge::get_page_body,
        super::routes::knowledge::write_page,
        super::routes::knowledge::list_history,
        super::routes::knowledge::preview_state,
        super::routes::knowledge::restore_state,
        super::routes::knowledge::add_raw_source,
        super::routes::knowledge::ingest,
        super::routes::knowledge::ingest_conversation,
        super::routes::knowledge::query_kb,
        super::routes::knowledge::lint,
        super::routes::knowledge::export_brkb,
        super::routes::knowledge::import_brkb,
        super::routes::knowledge::merge_bases,
        super::routes::knowledge::reclassify,
        super::routes::knowledge::override_credibility,
        super::routes::knowledge::check_model,
        super::routes::knowledge::get_active,
        super::routes::knowledge::set_active,
        super::routes::skills::skill_catalog_handler,
        super::routes::skills::set_session_skills,
        super::routes::skills::refresh_skill_catalog,
        super::routes::skills::preview_skill_package,
        super::routes::skills::install_skill_package,
        super::routes::skills::remove_skill_package,
        super::routes::skills::skill_updates_status,
        super::routes::skills::skill_update_history,
        super::routes::skills::check_skill_updates,
        super::routes::skills::check_selected_skill_updates,
        super::routes::skills::skill_update_notices,
        super::routes::skills::claim_skill_update_notices,
        super::routes::skills::apply_skill_updates,
        super::routes::skills::set_skill_update_settings,
        super::routes::skills::restore_skill_backup,
        super::routes::skills::delete_skill_backups,
    ),
    components(schemas(
        super::routes::a2ui::A2uiDiscovery,
        // Every `/crew` answer and refusal is a named schema (CROSSCUT-6); the contract test
        // in `routes/crew/openapi_contract_tests.rs` fails on an untyped one or a dangling
        // `$ref`, so a schema a route names but this list omits is caught there.
        super::routes::crew::wire::CrewError,
        super::routes::crew::wire::CrewErrorCode,
        super::routes::crew::wire::CrewInstitutionRefusal,
        super::routes::crew::wire::CrewConnectionView,
        super::routes::crew::wire::CrewTryNow,
        super::routes::crew::wire::CrewTryNowReason,
        biorouter::crew::CrewLink,
        biorouter::crew::CrewLinkState,
        biorouter::crew::CrewLinkReason,
        super::routes::crew::wire::CrewConnectionList,
        super::routes::crew::wire::CrewConnectionRemoved,
        super::routes::crew::wire::CrewDisconnected,
        super::routes::crew::wire::CrewCancelled,
        super::routes::crew::wire::CrewWorkspaceAnswer,
        super::routes::crew::wire::CrewRunList,
        super::routes::crew::wire::CrewRunCancellation,
        super::routes::crew::wire::CrewSessionGrant,
        super::routes::crew::wire::CrewGrantView,
        super::routes::crew::wire::CrewGrantList,
        super::routes::crew::wire::CrewRevocation,
        super::routes::crew::wire::CrewFileDiscarded,
        super::routes::crew::wire::CrewTransferList,
        super::routes::crew::wire::CrewTransferForgotten,
        super::routes::crew::wire::CrewPreviewImage,
        super::routes::crew::wire::DeleteWorkspaceRequest,
        super::routes::crew::wire::CrewWorkspaceDeleted,
        biorouter::crew::Connection,
        biorouter::crew::RemoteAccess,
        biorouter::crew::ServerAccess,
        biorouter::crew::ServerStorage,
        biorouter::crew::SaveConnection,
        biorouter::crew::PreparedDevice,
        biorouter::crew::AuthenticationPlan,
        biorouter::crew::AdmissionLabels,
        biorouter::crew::ChannelLabel,
        biorouter::crew::GrantRow,
        biorouter::crew::Revocation,
        biorouter::crew::CredentialStatus,
        biorouter::crew::authentication::AuthenticationSession,
        super::routes::crew_profile::SecretBody,
        biorouter_server::crew::transfers::FileRequest,
        biorouter_server::crew::transfers::FilePurpose,
        biorouter_server::crew::transfers::FileCapability,
        biorouter_server::crew::transfers::StartRequest,
        biorouter_server::crew::transfers::Receipt,
        biorouter_server::crew::transfers::PreviewRequest,
        biorouter_server::crew::local_files::Direction,
        super::routes::crew::CrewRequest,
        super::routes::crew::StartRunRequest,
        super::routes::crew::RunView,
        super::routes::crew::GrantSessionRequest,
        // `/crew/resolve`. `SelectorInput`, `SelectorKind` and `Resolution` are
        // `#[schema(inline)]` inside these two, so only the two are named here.
        super::routes::crew::ResolveRequest,
        super::routes::crew::ResolveResponse,
        super::routes::crew_observation::ObserveRequest,
        super::routes::crew_observation::ObserveEvent,
        super::routes::crew_observation::Initial,
        super::routes::crew_authentication::Prepare,
        // Workspace admission (S3a). utoipa registers nothing transitively (see
        // `ProviderAffiliation` below), so every core type these four routes'
        // bodies reach by `$ref` is named too: `InvitationSummary` flattens
        // `InvitationPreview`, which names `InvitationSourceKind`,
        // `ClusterMode` and `InvitationMissing`; the join answers name
        // `JoinState` and `JoinPerson`.
        super::routes::crew_authentication::FromInvitationRequest,
        super::routes::crew_authentication::FromInvitationResponse,
        super::routes::crew_authentication::InvitationSummary,
        super::routes::crew_authentication::JoinClaimed,
        super::routes::crew_authentication::AcknowledgeDevicesRequest,
        biorouter::crew::ClusterMode,
        biorouter::crew::authentication::InvitationAdvanced,
        biorouter::crew::authentication::InvitationPreview,
        biorouter::crew::authentication::InvitationSourceKind,
        biorouter::crew::authentication::InvitationMissing,
        biorouter::crew::authentication::InvitationText,
        biorouter::crew::authentication::JoinStatus,
        biorouter::crew::authentication::JoinState,
        biorouter::crew::authentication::JoinPerson,
        biorouter::crew::authentication::LoginMismatch,
        // Account ownership (AO-3, AO-9, AO-10, AO-12): `rejoin` and `account` answer these,
        // and a connection view lists `NewDevice`; each names the others by `$ref`.
        biorouter::crew::authentication::AccountStatus,
        biorouter::crew::authentication::AccountJoined,
        biorouter::crew::authentication::AccountRole,
        biorouter::crew::authentication::AccountAdmission,
        biorouter::crew::authentication::EvictedDevice,
        biorouter::crew::NewDevice,
        super::routes::crew::wire::CrewPersonReadView,
        super::routes::crew::wire::CrewSetupJobs,
        // "Start it for me" (D-HOST): the request, the run and what it names by `$ref`.
        biorouter::crew::HostStartRequest,
        biorouter::crew::HostStartStatus,
        biorouter::crew::HostStartState,
        biorouter::crew::StartOutput,
        biorouter::crew::HostStartError,
        // Setting Crew up on a server (OW-9): the request, the job and what they name by `$ref`.
        biorouter::crew::SetupRequest,
        biorouter::crew::SetupTarget,
        biorouter::crew::SetupIntent,
        biorouter::crew::SetupStatus,
        biorouter::crew::SetupState,
        biorouter::crew::SetupStage,
        biorouter::crew::SetupStageName,
        biorouter::crew::SetupStageState,
        biorouter::crew::SetupServer,
        biorouter::crew::SetupInstalled,
        biorouter::crew::SetupArtifact,
        biorouter::crew::SetupOutcome,
        biorouter::crew::SetupError,
        biorouter::crew::ContextDraft,
        // Crew's change feed (WI-15): kinds and IDs only.
        biorouter::crew::changes::CrewChangesDelta,
        biorouter::crew::changes::CrewChange,
        // Trusting an unknown host key the person verified (D2).
        super::routes::crew_host_keys::HostKeyReadRequest,
        super::routes::crew_host_keys::HostKeyTrustRequest,
        biorouter::crew::host_keys::HostKeyRead,
        biorouter::crew::host_keys::HostKeyTrusted,
        super::routes::crew_setup::SetupSignIn,
        super::routes::crew_transfers::Resume,
        biorouter::security::computer_use::ComputerUseStatus,
        biorouter::security::computer_use::ComputerUseGrantLevel,
        super::routes::computer_use::ComputerUseSessionRequest,
        super::routes::computer_use::ComputerUseConsentRequest,
        biorouter::security::browser_use::BrowserUseStatus,
        biorouter::security::browser_use::BrowserGrant,
        biorouter::security::browser_use::ActLifetime,
        super::routes::browser_use::BrowserUseSessionRequest,
        super::routes::browser_use::BrowserUseConsentRequest,
        super::routes::config_management::UpsertConfigQuery,
        super::routes::config_management::ConfigKeyQuery,
        super::routes::config_management::PurgeExtensionCredentialsRequest,
        biorouter::config::extension_credentials::ExtensionCredential,
        super::routes::config_management::DetectProviderRequest,
        super::routes::config_management::DetectProviderResponse,
        super::routes::config_management::DetectableProvider,
        super::routes::config_management::DetectableProvidersResponse,
        super::routes::config_management::PrivacyDisclosureResponse,
        super::routes::config_management::ConfigResponse,
        super::routes::config_management::ConfigRecoveryReport,
        super::routes::config_management::ProvidersResponse,
        super::routes::config_management::ProviderDetails,
        super::routes::provider_profiles::ProviderProfile,
        super::routes::provider_profiles::ProviderProfileProvider,
        super::routes::provider_profiles::ProviderProfiles,
        super::routes::provider_profiles::UpsertProviderProfile,
        super::routes::provider_profiles::RenameProviderAccount,
        super::routes::setup_fields::SetupFieldsResponse,
        super::routes::setup_fields::TargetSetupField,
        biorouter::providers::setup_fields::SetupField,
        biorouter::providers::setup_fields::FieldKind,
        biorouter::providers::setup_fields::FieldPlace,
        // `ProviderDetails.affiliation` is `Option<ProviderAffiliation>`, and
        // utoipa does NOT register nested types transitively — it emits a `$ref`
        // to a component that was never added. The spec then still generates
        // (the Rust side is happy), and the failure lands on the *client*
        // generator: `Missing $ref pointer "#/components/schemas/
        // ProviderAffiliation"`, which reads like a tooling bug rather than a
        // missing line here. All three levels of the tree need naming.
        biorouter::providers::base::ProviderAffiliation,
        biorouter::providers::base::ProviderAffiliationKind,
        biorouter::providers::base::AffiliationInstitution,
        super::routes::config_management::SlashCommandsResponse,
        super::routes::config_management::SlashCommand,
        super::routes::config_management::CommandType,
        super::routes::config_management::ExtensionResponse,
        super::routes::config_management::ExtensionQuery,
        super::routes::config_management::ToolPermission,
        super::routes::config_management::UpsertPermissionsQuery,
        super::routes::config_management::UpdateCustomProviderRequest,
        super::routes::config_management::CheckProviderRequest,
        super::routes::config_management::CheckProviderResponse,
        super::routes::config_management::SetProviderRequest,
        super::routes::config_management::ProviderSetupAccess,
        super::routes::config_management::PricingQuery,
        super::routes::config_management::PricingResponse,
        super::routes::config_management::PricingData,
        super::routes::action_required::ElicitationResponseRequest,
        super::routes::action_required::ConfirmToolActionRequest,
        super::routes::folder_access::FolderAccessSessionQuery,
        super::routes::folder_access::RevokeFolderAccessRequest,
        biorouter::folder_access::FolderGrantView,
        super::routes::action_required::SubmitSecretsRequest,
        super::routes::action_required::CrewStepResponseRequest,
        super::routes::action_required::CrewStepOutcome,
        super::routes::action_required::ModelStepDismissRequest,
        biorouter::catalog::CatalogDelta,
        biorouter::session_meta::SessionMetaDelta,
        biorouter::session_meta::SessionMetaChanged,
        biorouter::catalog::CatalogChanged,
        biorouter::catalog::CatalogChangeReason,
        biorouter::catalog::CatalogEntryChange,
        biorouter::catalog::CatalogExtensionChange,
        biorouter::catalog::CatalogSkillChange,
        biorouter::catalog::SettingDelta,
        biorouter::catalog::SettingOwner,
        super::routes::marketplace::MarketplaceCreditsResponse,
        super::routes::marketplace::MarketplaceCreditsSource,
        biorouter::marketplace_credits::MarketplaceCreditLine,
        biorouter::marketplace_credits::CreditOrigin,
        biorouter::icons::sources::PackageIcons,
        biorouter::icons::sources::PackageIcon,
        biorouter::icons::sources::PackageIconMark,
        super::routes::reply::ChatRequest,
        super::routes::reply::InterruptRequest,
        super::routes::reply::InterruptAccepted,
        super::routes::reply::InterruptRefusal,
        super::routes::reply::InterruptRefusalReason,
        biorouter::agents::SteerWaitReason,
        biorouter::conversation::message::SteerOutcome,
        super::routes::reply::CancelTurnRequest,
        super::routes::reply::CancelTurnResponse,
        super::routes::reply::CancelTurnConflictResponse,
        super::routes::reply::CancelTurnConflict,
        super::routes::reply::AbandonContinuationLeaseRequest,
        super::routes::reply::AbandonContinuationLeaseResponse,
        super::routes::reply::ContinuationLeaseErrorResponse,
        super::routes::session::ImportSessionRequest,
        super::routes::session::SessionListResponse,
        super::routes::session::SessionDetail,
        super::routes::session::PrivacyBasis,
        super::routes::session::PrivacyBasisKind,
        super::routes::session::PrivacyBasisSource,
        biorouter::privacy::decision_axes::HostLabel,
        super::routes::session::SidebarSessionListResponse,
        biorouter::session::SessionSummary,
        biorouter::session::SessionOrigin,
        biorouter::session::AcpOrigin,
        // #56: `Session::privacy_tier` and `SessionSummary::privacy_tier`.
        // utoipa emits a `$ref` for a nested `ToSchema`, so without the
        // component registered both schemas point at a definition that is not
        // in the document and the generated TS client has no
        // `SessionClassification` union for the sidebar badge to switch on.
        // Same reason `ProviderTier` is registered below.
        SessionClassification,
        super::routes::session::UpdateSessionNameRequest,
        super::routes::session::UpdateSessionUserWorkflowValuesRequest,
        super::routes::session::UpdateSessionUserWorkflowValuesResponse,
        super::routes::session::EditType,
        super::routes::session::EditMessageRequest,
        super::routes::session::EditMessageResponse,
        super::routes::session::DivergeSessionRequest,
        super::routes::session::DivergeSessionResponse,
        super::routes::session::DeclassifySessionRequest,
        super::routes::session::DeclassifySessionResponse,
        super::routes::session::SessionExtensionsResponse,
        super::routes::session::RunningSessionsResponse,
        super::routes::session::RunningTurnPhase,
        // `GET /sessions/{session_id}/subagents`: one chat's subagents and its
        // orchestration plan, as every surface draws them.
        biorouter::agents::subagent_roster::SessionSubagents,
        biorouter::agents::subagent_roster::SubagentRow,
        biorouter::agents::subagent_roster::SubagentRunStatus,
        biorouter::agents::orchestration_plan::OrchestrationSnapshot,
        biorouter::agents::orchestration_plan::PhaseSnapshot,
        biorouter::agents::orchestration_plan::PhaseCounts,
        biorouter::agents::orchestration_plan::PhaseKind,
        biorouter::agents::orchestration_plan::PhaseStatus,
        // A phase's decision gate, as `PhaseSnapshot::gate` names it, and
        // the enums its `owner` and `personDecision` fields name, and who
        // gave its last verdict (`lastJudge`).
        biorouter::agents::orchestration_plan::PhaseGateSnapshot,
        biorouter::agents::orchestration_plan::GateOwner,
        biorouter::agents::orchestration_plan::PersonGateAction,
        biorouter::agents::orchestration_plan::GateJudge,
        biorouter::agents::orchestration_plan::GateJudgeKind,
        // `/sessions/{session_id}/phase-gates/{phase_id}`: the gate the
        // person sets, their decision about it, and what the write did.
        biorouter::agents::orchestration_plan::PhaseGateSpec,
        biorouter::agents::orchestration_plan::PersonGateChoice,
        super::routes::decisions::PhaseGateDecisionRequest,
        super::routes::decisions::PhaseGateResponse,
        // Decision models (`routes::decisions`): the catalog, an ad hoc
        // decision, one chat's decision log and its decision settings. utoipa
        // 4 collects no nested schema, so every type a field names is here.
        super::routes::decisions::DecisionModelInfo,
        super::routes::decisions::DecisionSettingsWrite,
        super::routes::decisions::DecisionSettingsSaved,
        super::routes::decisions::PhaseGateWrite,
        super::routes::decisions::PublicDecisionConfirmation,
        super::routes::agent::StartedSession,
        biorouter::decision::ChatEffect,
        biorouter::privacy::decision_axes::TierEffect,
        super::routes::decisions::DecisionModelsResponse,
        super::routes::decisions::DecideRequest,
        super::routes::decisions::DecideResponse,
        super::routes::decisions::DecisionChatResponse,
        // `/decisions/models/install`: what can be installed into the Ollama
        // on this computer, and how the current or last install is going.
        super::routes::decisions::DecisionInstallStatus,
        super::routes::decisions::DecisionInstallRequest,
        super::routes::decisions::InstallableDecisionModelInfo,
        super::routes::decisions::OllamaPlaceInfo,
        super::routes::decisions::OllamaPlaceState,
        super::routes::decisions::DecisionInstallJob,
        super::routes::decisions::DecisionInstallState,
        super::routes::decisions::DecisionInstallRuntime,
        super::routes::decisions::DecisionInstallSuitability,
        biorouter::providers::llamacpp_decision_server::DecisionSuitability,
        biorouter::decision::types::DecisionKind,
        biorouter::decision::types::DecisionKindTag,
        biorouter::decision::types::Threshold,
        biorouter::decision::types::Question,
        biorouter::decision::types::ContextMessage,
        biorouter::decision::types::DecisionContext,
        biorouter::decision::types::Answer,
        biorouter::decision::types::ProbabilitySource,
        biorouter::decision::types::DecisionAdapter,
        biorouter::decision::types::DecisionModelRef,
        biorouter::decision::types::DecisionUsage,
        biorouter::decision::types::Decision,
        biorouter::decision::types::DecisionOrigin,
        biorouter::decision::types::DecisionChunk,
        biorouter::decision::types::ChunkOutcome,
        biorouter::decision::DecisionOutcome,
        biorouter::decision::log::DecisionRecord,
        biorouter::decision::log::DecisionDetail,
        biorouter::decision::log::DecisionQuery,
        biorouter::decision::log::DecisionPage,
        biorouter::decision::log::DecisionAggregate,
        biorouter::decision::log::DecisionTurnSummary,
        biorouter::decision::log::SessionDecisionSummary,
        // `MessageMetadata::decision_summary`: a turn's decision calls, drawn
        // as ONE transcript marker.
        biorouter::decision::log::DecisionTurnMarker,
        biorouter::decision::log::DecisionTurnMarkerItem,
        biorouter::decision::settings::DecisionSettings,
        biorouter::decision::settings::MonitorCriterion,
        biorouter::decision::settings::MonitorTiming,
        biorouter::decision::settings::MonitorAction,
        biorouter::decision::settings::MonitorErrorPolicy,
        biorouter::decision::settings::MonitorWindow,
        // `MonitorCriterion::direction` and `MonitorCriterion::set_by`.
        biorouter::decision::settings::MonitorDirection,
        biorouter::decision::settings::MonitorOwner,
        biorouter::decision::settings::DecisionChatSettings,
        super::routes::reset::ResetCategory,
        super::routes::reset::ResetCounts,
        super::routes::reset::ResetPreviewResponse,
        super::routes::reset::ResetRequest,
        super::routes::reset::ResetResponse,
        super::routes::reset::ResetErrorResponse,
        Message,
        MessageContent,
        MessageMetadata,
        // utoipa 4.x does NOT auto-collect nested schemas, so a type only ever
        // reached through another type's field must be listed here too. Omitting
        // these two leaves `MessageMetadata.provenance` pointing at a
        // `#/components/schemas/MessageProvenance` that does not exist, and
        // `just generate-openapi` aborts in `@hey-api/openapi-ts` with
        // `MissingPointerError` rather than merely producing a stale client.
        MessageProvenance,
        ProvenanceKind,
        TokenState,
        ContentSchema,
        EmbeddedResourceSchema,
        ImageContentSchema,
        AnnotationsSchema,
        TextContentSchema,
        RawTextContentSchema,
        RawImageContentSchema,
        RawAudioContentSchema,
        RawEmbeddedResourceSchema,
        RawResourceSchema,
        ToolResponse,
        ToolRequest,
        ToolConfirmationRequest,
        ActionRequired,
        ActionRequiredData,
        // #107: referenced by `ActionRequiredData::SecretRequest`. Without both
        // registered here the generated spec carries a dangling `$ref` and the
        // TypeScript client generator dies on it rather than emitting a partial
        // type — the failure is loud, but only at `npm run generate-api`.
        SecretKeyRequest,
        SecretDestination,
        // Models PR 4: a provider card's field hint and provider line, referenced by the two
        // above, for the same reason.
        SecretFieldHint,
        SecretFieldKind,
        ProviderCardLine,
        // Referenced by `ActionRequiredData::CrewStep`, for the same reason as the two above.
        CrewStepRequest,
        CrewSignInTarget,
        CrewVaultAction,
        // Referenced by `ActionRequiredData::ModelStep` (Models PR 5).
        ModelStepRequest,
        ModelInstallTarget,
        ModelSignInAgent,
        ToolPreview,
        ToolPreviewLine,
        ToolPreviewLineKind,
        ToolRisk,
        ThinkingContent,
        RedactedThinkingContent,
        FrontendToolRequest,
        ResourceContentsSchema,
        SystemNotificationType,
        SystemNotificationContent,
        MessageEvent,
        // #59: the per-row ids `MessageEvent::MessagesPersisted` publishes.
        PersistedMessage,
        TurnErrorScope,
        JsonObjectSchema,
        RoleSchema,
        ProviderMetadata,
        // #56: `ProviderMetadata::tier`. Without the component registered the
        // generated TS client has no `ProviderTier` union for the renderer's
        // grouping to switch on.
        ProviderTier,
        ProviderType,
        LoadedProvider,
        ProviderEngine,
        DeclarativeProviderConfig,
        ExtensionEntry,
        ExtensionConfig,
        ConfigKey,
        Envs,
        WorkflowManifest,
        ToolSchema,
        ToolAnnotationsSchema,
        ToolInfo,
        PermissionLevel,
        PrincipalType,
        ModelInfo,
        ModelConfig,
        ReasoningEffort,
        Session,
        SessionInsights,
        ActivityWindow,
        DailyActivity,
        ModelUsageRow,
        super::routes::session::SessionModelUsageResponse,
        UsageGroup,
        UsageReportRow,
        UsageReportChat,
        UsageChatKind,
        UsageSummary,
        UsageTotals,
        super::routes::usage::UsageReportResponse,
        super::routes::usage::UsageSummaryResponse,
        super::routes::usage::UpdateUsageLimitsRequest,
        super::routes::usage::UsageLimitsResponse,
        super::routes::compaction::SessionCompactionResponse,
        super::routes::compaction::SetSessionCompactionRequest,
        super::routes::usage_limit::SessionUsageLimitResponse,
        super::routes::figures::FigureLookRequest,
        super::routes::figures::FigureLookResponse,
        biorouter::agents::figure_looks::QuickLook,
        super::routes::settings::SettingsUndoResponse,
        biorouter::settings::window::ClientState,
        biorouter::settings::window::ClientSurface,
        biorouter::settings::window::AppliedChange,
        biorouter::settings::window::SkippedChange,
        biorouter::settings::window::SkipReason,
        super::routes::usage_limit::SetSessionUsageLimitRequest,
        super::routes::usage_limit::EffectiveChatLimit,
        super::routes::usage_limit::ChatUsageLimitOverride,
        super::routes::usage_limit::UsageLimitAmounts,
        super::routes::usage_limit::UsageLimitUsed,
        super::routes::usage_limit::UsageLimitNextRequest,
        super::routes::usage_limit::UsageLimitMode,
        super::routes::usage_limit::UsageLimitSource,
        super::routes::usage_limit::UsageLimitReason,
        SessionType,
        SystemInfo,
        Conversation,
        IconSchema,
        biorouter::session::extension_data::ExtensionData,
        super::routes::schedule::CreateScheduleRequest,
        super::routes::schedule::UpdateScheduleRequest,
        super::routes::schedule::KillJobResponse,
        super::routes::schedule::InspectJobResponse,
        biorouter::scheduler::ScheduledJob,
        biorouter::scheduler::ScheduledRunDiagnostics,
        super::routes::active_work::ActiveWorkItemDto,
        super::routes::active_work::ActiveWorkResponse,
        super::routes::active_work::CancelActiveWorkResponse,
        super::routes::schedule::RunNowResponse,
        super::routes::schedule::ListSchedulesResponse,
        super::routes::schedule::SessionsQuery,
        super::routes::schedule::SessionDisplayInfo,
        super::routes::workflow::CreateWorkflowRequest,
        super::routes::workflow::AuthorRequest,
        super::routes::workflow::CreateWorkflowResponse,
        super::routes::workflow::EncodeWorkflowRequest,
        super::routes::workflow::EncodeWorkflowResponse,
        super::routes::workflow::DecodeWorkflowRequest,
        super::routes::workflow::DecodeWorkflowResponse,
        super::routes::workflow::ScanWorkflowRequest,
        super::routes::workflow::ScanWorkflowResponse,
        super::routes::workflow::ListWorkflowResponse,
        super::routes::workflow::ScheduleWorkflowRequest,
        super::routes::workflow::SetSlashCommandRequest,
        super::routes::workflow::DeleteWorkflowRequest,
        super::routes::workflow::SaveWorkflowRequest,
        super::routes::workflow::SaveWorkflowResponse,
        super::routes::errors::ErrorResponse,
        super::routes::workflow::ParseWorkflowRequest,
        super::routes::workflow::ParseWorkflowResponse,
        super::routes::workflow::WorkflowToYamlRequest,
        super::routes::workflow::WorkflowToYamlResponse,
        biorouter::workflow::Workflow,
        biorouter::workflow::Author,
        biorouter::workflow::Settings,
        biorouter::workflow::WorkflowKnowledgeBases,
        biorouter::workflow::WorkflowParameter,
        biorouter::workflow::WorkflowParameterInputType,
        biorouter::workflow::WorkflowParameterRequirement,
        biorouter::workflow::Response,
        biorouter::workflow::SubWorkflow,
        // `Workflow::orchestration_plan`: the phase plan a workflow's chat
        // starts with. (`Workflow::decision_settings` names the
        // `DecisionSettings` registered above.)
        biorouter::workflow::supervision::WorkflowPlan,
        biorouter::workflow::supervision::WorkflowPhase,
        biorouter::workflow::supervision::WorkflowGate,
        // #113: the canonical skill catalog. utoipa does NOT register nested
        // types transitively, so every one of these has to be named — see the
        // `ProviderAffiliation` note above for what a missing one looks like
        // (a `$ref` the TypeScript generator cannot resolve, reported as a
        // tooling bug rather than as a missing line here).
        super::routes::skills::SessionSkillsRequest,
        super::routes::skills::ImportRequest,
        super::routes::skills::ImportChoice,
        super::routes::skills::ImportResult,
        super::routes::skills::RemovePackageRequest,
        biorouter::agents::skill_package::ImportPreview,
        biorouter::agents::skill_package::ImportKind,
        biorouter::agents::skill_package::Evidence,
        biorouter::agents::skill_package::Ambiguity,
        biorouter::agents::skill_package::PlannedSkill,
        biorouter::agents::skill_package::SourceProvenance,
        biorouter::agents::skill_package::InstalledPackage,
        super::routes::skills::SessionSkillsResponse,
        biorouter::agents::skill_catalog::CatalogView,
        biorouter::agents::skill_catalog::CatalogSkill,
        biorouter::agents::skill_catalog::CatalogBundle,
        biorouter::agents::skill_catalog::Removal,
        biorouter::agents::skill_catalog::SwitchState,
        // BAAM skill updates (docs/extensions/skill-updates.md).
        biorouter::agents::skill_package::update::BaamSummary,
        biorouter::agents::skill_package::update::UpdateState,
        biorouter::agents::skill_package::update::PersonAction,
        biorouter::agents::skill_package::update::SkillUpdateItem,
        biorouter::agents::skill_package::update::SkillUpdateStatus,
        biorouter::agents::skill_package::update::SkillUpdatesOverview,
        biorouter::agents::skill_package::update::HistoryResult,
        biorouter::agents::skill_package::update::HistoryLine,
        biorouter::agents::skill_package::update::NoticeSurface,
        biorouter::agents::skill_package::update::NoticeKind,
        biorouter::agents::skill_package::update::NoticeShown,
        biorouter::agents::skill_package::update::SkillNotice,
        biorouter::agents::skill_package::update::RunReport,
        biorouter::agents::skill_package::receipt::ReceiptShape,
        biorouter::agents::skill_package::receipt::UpdatesMode,
        biorouter::agents::skill_package::backup::BackupEntry,
        biorouter::agents::skill_package::backup::BackupMeta,
        biorouter::agents::skill_package::backup::BackupReason,
        biorouter::agents::skill_package::backup::VersionDigest,
        super::routes::skills::CheckSelectedSkillUpdatesRequest,
        super::routes::skills::SkillUpdateCheckResponse,
        super::routes::skills::ClaimSkillNoticesRequest,
        super::routes::skills::ApplySkillUpdatesRequest,
        super::routes::skills::SkillUpdateChangeResponse,
        super::routes::skills::SkillUpdateSettingsRequest,
        super::routes::skills::RestoreSkillBackupRequest,
        super::routes::skills::DeleteSkillBackupsRequest,
        super::routes::skills::RemovedPackage,
        biorouter::agents::skill_catalog::PackageSummary,
        biorouter::agents::skill_catalog::SkillRoot,
        biorouter::agents::skill_catalog::SkillSource,
        biorouter::agents::skill_catalog::SkillSourceKind,
        biorouter::agents::skill_catalog::SkillState,
        biorouter::agents::skill_catalog::SessionState,
        biorouter::agents::skill_redirects::CarriedChoice,
        biorouter::agents::types::RetryConfig,
        biorouter::agents::types::SuccessCheck,
        super::routes::agent::UpdateProviderRequest,
        // #56 Gate A: the typed body of `/agent/update_provider`'s 409. utoipa
        // emits a `$ref` for a response `body =`, so without the component
        // registered the document points at a definition it does not contain
        // and the generated TS client has no `PrivacyBarrierBody` for the
        // renderer's repair card to switch on.
        super::routes::agent::PrivacyBarrierBody,
        super::routes::agent::GetToolsQuery,
        super::routes::agent::CallableToolCountQuery,
        super::routes::agent::CallableToolCountResponse,
        super::routes::agent::ReadResourceRequest,
        super::routes::agent::ReadResourceResponse,
        super::routes::agent::CallToolRequest,
        super::routes::agent::CallToolResponse,
        super::routes::agent::StartAgentRequest,
        super::routes::agent::ResumeAgentRequest,
        super::routes::agent::StopAgentRequest,
        super::routes::agent::RestartAgentRequest,
        super::routes::agent::UpdateWorkingDirRequest,
        super::routes::agent::UpdateFromSessionRequest,
        super::routes::agent::AddExtensionRequest,
        super::routes::agent::CrossAffiliationGrantRequest,
        super::routes::agent::CrossAffiliationGrantResponse,
        super::routes::agent::RemoveExtensionRequest,
        super::routes::agent::ResumeAgentResponse,
        super::routes::agent::ActiveTurnRef,
        super::routes::agent::AgentInitializationError,
        super::routes::agent::PendingContinuationRef,
        super::routes::agent::PendingContinuationOwnership,
        super::routes::agent::RestartAgentResponse,
        super::routes::reply::RecoverContinuationAction,
        super::routes::reply::RecoverContinuationRequest,
        super::routes::reply::RecoverContinuationResponse,
        biorouter::agents::ExtensionLoadResult,
        super::routes::setup::SetupResponse,
        super::routes::coding_agents::CodingAgentStatusResponse,
        super::routes::coding_agents::CodingAgentAccountsResponse,
        biorouter::providers::coding_agent::accounts::CodingAgentAccount,
        biorouter::providers::coding_agent::accounts::CodingAgentAccountState,
        super::routes::coding_agents::CodingAgentUpdateResponse,
        biorouter::providers::coding_agent::catalog::CatalogRead,
        biorouter::providers::coding_agent::catalog::CatalogModel,
        biorouter::providers::coding_agent::catalog::CatalogSource,
        biorouter::providers::coding_agent::catalog::CatalogReason,
        biorouter::providers::coding_agent::update::UpdateReport,
        biorouter::providers::coding_agent::update::UpdateOutcome,
        biorouter::providers::coding_agent::discovery::AgentAvailability,
        biorouter::providers::coding_agent::discovery::AuthState,
        biorouter::providers::coding_agent::discovery::CodingAgentKind,
        super::routes::llamacpp::LlamaCppModel,
        super::routes::llamacpp::LlamaCppSuitability,
        super::routes::llamacpp::LlamaCppStatusResponse,
        super::routes::llamacpp::LlamaCppSystemInfo,
        super::routes::llamacpp::LlamaCppEnsureRequest,
        super::routes::llamacpp::LlamaCppWarmupRequest,
        super::routes::llamacpp::LlamaCppWarmupResponse,
        super::routes::llamacpp::LlamaCppDeleteRequest,
        super::routes::llamacpp::LlamaCppDeleteResponse,
        super::routes::llamacpp::LlamaCppDecisionStatus,
        super::routes::llamacpp::LlamaCppDecisionModel,
        biorouter::providers::llamacpp_decision_server::DecisionSidecarStatus,
        biorouter::providers::llamacpp_decision_server::DecisionFilesState,
        super::routes::models::StartChecksRequest,
        super::routes::models::StartChecksResponse,
        super::routes::models::LeftOut,
        biorouter::model_setup::TargetKind,
        biorouter::model_setup::CheckTarget,
        biorouter::model_setup::destinations::Destination,
        biorouter::model_setup::destinations::DestinationDefault,
        biorouter::model_setup::checks::Outcome,
        biorouter::model_setup::checks::StepResult,
        biorouter::model_setup::checks::ModelCheck,
        biorouter::model_setup::checks::TargetPhase,
        biorouter::model_setup::checks::TargetProgress,
        biorouter::model_setup::checks::CheckJobView,
        biorouter::model_setup::status::RowState,
        biorouter::model_setup::status::ModelRow,
        biorouter::model_setup::status::ModelStatus,
        super::routes::ollama::OllamaRecommendedModel,
        super::routes::ollama::OllamaSuitability,
        super::routes::ollama::OllamaRecommendationsResponse,
        super::routes::ollama::OllamaContextWindowResponse,
        super::routes::ollama::OllamaReadiness,
        super::routes::ollama::OllamaPullRequest,
        super::routes::dictation::DictationTargetKind,
        super::routes::dictation::DictationStreamRequest,
        super::routes::dictation::DictationStreamCreated,
        super::routes::dictation_history::DictationHistoryChat,
        super::routes::dictation::DictationAudioAck,
        super::routes::dictation::DictationTranscript,
        super::routes::dictation::DictationTranscriptChange,
        super::routes::dictation::DictationTranscriptSegment,
        super::routes::dictation::DictationTranscriptRetry,
        super::routes::dictation::DictationTranscriptTimings,
        super::routes::dictation::DictationTranscriptPending,
        super::routes::dictation::DictationBiasScope,
        super::routes::dictation::DictationErrorBody,
        super::routes::dictation::DictationStatus,
        super::routes::dictation::DictationEngine,
        super::routes::dictation::DictationEngineState,
        super::routes::dictation::DictationModel,
        super::routes::dictation::DictationModelLocation,
        super::routes::dictation::DictationSuitability,
        super::routes::dictation::DictationInstallJob,
        super::routes::dictation::DictationInstallPhase,
        super::routes::dictation::DictationPolicyView,
        super::routes::dictation::DictationLimits,
        super::routes::dictation::DictationQueue,
        super::routes::dictation::DictationModelRequest,
        super::routes::dictation::DictationInstallStarted,
        super::routes::dictation::DictationCancelled,
        super::routes::dictation::DictationModelsRemoved,
        super::routes::dictation::DictationSelectRequest,
        super::routes::dictation::DictationSelection,
        super::routes::dictation::DictationRescan,
        super::routes::dictation::DictationBench,
        super::routes::dictation_history::DictationHistoryErrorBody,
        super::routes::dictation_history::DictationHistorySurface,
        super::routes::dictation_history::DictationHistoryEntryView,
        super::routes::dictation_history::DictationHistoryList,
        super::routes::dictation_history::DictationHistoryIdsRequest,
        super::routes::dictation_history::DictationHistoryDeleted,
        super::routes::dictation_history::DictationHistoryClearRequest,
        super::routes::dictation_history::DictationHistoryTierRequest,
        super::routes::dictation_history::DictationHistoryEntryAnswer,
        super::routes::dictation_history::DictationHistoryAuthority,
        super::routes::dictation_history::DictationHistorySettings,
        super::routes::dictation_history::DictationHistorySettingsRequest,
        super::routes::dictionary::DictionaryErrorBody,
        super::routes::dictionary::DictionaryTier,
        super::routes::dictionary::DictionaryEntryStatus,
        super::routes::dictionary::DictionaryEntrySource,
        super::routes::dictionary::DictionaryTermKind,
        super::routes::dictionary::DictionaryMatch,
        super::routes::dictionary::DictionaryBias,
        super::routes::dictionary::DictionaryAgentWrites,
        super::routes::dictionary::DictionaryProvenanceReason,
        super::routes::dictionary::DictionaryProvenance,
        super::routes::dictionary::DictionaryMisrecognition,
        super::routes::dictionary::DictionaryInstitution,
        super::routes::dictionary::DictionaryAffiliation,
        super::routes::dictionary::DictionaryEntryView,
        super::routes::dictionary::DictionaryStatusFilter,
        super::routes::dictionary::DictionaryEntryList,
        super::routes::dictionary::DictionaryAddRequest,
        super::routes::dictionary::DictionaryEntryAnswer,
        super::routes::dictionary::DictionaryEditRequest,
        super::routes::dictionary::DictionaryEntryChanged,
        super::routes::dictionary::DictionaryUndoAgentAddRequest,
        super::routes::dictionary::DictionaryTierRequest,
        super::routes::dictionary::DictionaryIdsRequest,
        super::routes::dictionary::DictionaryDeleted,
        super::routes::dictionary::DictionaryKept,
        super::routes::dictionary::DictionaryAccepted,
        super::routes::dictionary::DictionaryDismissed,
        super::routes::dictionary::DictionaryImportFormat,
        super::routes::dictionary::DictionaryImportRequest,
        super::routes::dictionary::DictionaryImportInvalid,
        super::routes::dictionary::DictionaryImportAnswer,
        super::routes::dictionary::DictionaryObservationKind,
        super::routes::dictionary::DictionaryObservation,
        super::routes::dictionary::DictionaryObservationsRequest,
        super::routes::dictionary::DictionaryAllowance,
        super::routes::dictionary::DictionaryAuthority,
        super::routes::dictionary::DictionarySettings,
        super::routes::dictionary::DictionarySuggestionMeasure,
        super::routes::dictionary::DictionaryScanState,
        super::routes::dictionary::DictionaryScan,
        super::routes::dictionary::DictionarySettingsRequest,
        super::routes::dictionary::DictionaryActivationRequest,
        biorouter::managed::Allowance,
        biorouter::providers::ollama::OllamaInstalledModel,
        biorouter::providers::llamacpp_sidecar::ModelCacheStatus,
        biorouter::providers::llamacpp_sidecar::SidecarStatus,
        biorouter::providers::llamacpp_sidecar::SidecarState,
        super::routes::memory::MemoryInventoryResponse,
        super::routes::memory::MemoryDeleteEntryRequest,
        super::routes::memory::MemoryDeleteEntryResponse,
        super::routes::memory::MemoryDeleteCategoryRequest,
        super::routes::memory::MemoryDeleteCategoryResponse,
        super::routes::memory::review::ReviewScope,
        super::routes::memory::review::ReviewDraft,
        super::routes::memory::review::ReviewPage,
        super::routes::memory::review::ReviewApproval,
        super::routes::memory::review::ReviewSelection,
        biorouter_mcp::MemoryStoreInventory,
        biorouter_mcp::MemoryCategoryInventory,
        biorouter_mcp::MemoryEntry,
        biorouter_mcp::MemoryScope,
        super::tunnel::TunnelInfo,
        super::tunnel::TunnelState,
        // knowledge types
        biorouter_mcp::knowledge::types::Manifest,
        // `Manifest::format` and `CreateBaseBody::format` both name it, so it
        // is a `$ref` from two places; an unregistered one is a dangling
        // reference that surfaces as a broken `types.gen.ts` rather than as a
        // generator error (DR-6).
        biorouter_mcp::knowledge::types::KbFormat,
        biorouter_mcp::knowledge::types::Graph,
        biorouter_mcp::knowledge::types::GraphNode,
        biorouter_mcp::knowledge::types::GraphEdge,
        // `GraphEdge::quantitative`'s value type. Registered because utoipa
        // emits a `$ref` to any named `ToSchema` a field mentions, and an
        // unregistered one is a dangling reference the generator does not
        // complain about — it surfaces as a broken `types.gen.ts`.
        biorouter_mcp::knowledge::types::QuantitativeValue,
        biorouter_mcp::knowledge::types::HistoryEntry,
        biorouter_mcp::knowledge::types::ChangeKind,
        biorouter_mcp::knowledge::types::Credibility,
        biorouter_mcp::knowledge::types::CredibilityTier,
        biorouter_mcp::knowledge::types::ModelRef,
        biorouter_mcp::knowledge::types::SourceMeta,
        biorouter_mcp::knowledge::types::PageKind,
        biorouter_mcp::knowledge::store::PageRef,
        biorouter_mcp::knowledge::store::PageContent,
        // knowledge route DTOs
        super::routes::knowledge::CreateBaseBody,
        super::routes::knowledge::SetDefaultModelBody,
        super::routes::knowledge::ListPagesQuery,
        super::routes::knowledge::ReadPageQuery,
        super::routes::knowledge::ReadPageResponse,
        super::routes::knowledge::LocationResponse,
        super::routes::knowledge::IngestConversationBody,
        super::routes::knowledge::WritePageBody,
        super::routes::knowledge::CommitResponse,
        super::routes::knowledge::HistoryQuery,
        super::routes::knowledge::PreviewBody,
        super::routes::knowledge::PreviewResponse,
        super::routes::knowledge::RestoreBody,
        super::routes::knowledge::RestoreResponse,
        super::routes::knowledge::RawSourceResponse,
        super::routes::knowledge::CredibilityResponse,
        super::routes::knowledge::IngestBody,
        super::routes::knowledge::QueryBody,
        super::routes::knowledge::LintBody,
        super::routes::knowledge::MergeBody,
        biorouter_mcp::knowledge::merge::MergeReport,
        biorouter_mcp::knowledge::merge::Rename,
        biorouter_mcp::knowledge::merge::RawDedup,
        biorouter_mcp::knowledge::merge::CarriedPage,
        // The lint stream's terminal `event: done` payload (`LintResult`) and
        // the typed findings inside it. Registered as components without being
        // any path's response body, because the response IS an event stream —
        // declaring it as the body would type the generated client's return
        // value as JSON and be wrong at runtime. See `routes::knowledge::lint`.
        biorouter_mcp::knowledge::macros::lint::LintResult,
        biorouter_mcp::knowledge::macros::lint::LintReport,
        biorouter_mcp::knowledge::validate::Diagnostics,
        biorouter_mcp::knowledge::validate::Diagnostic,
        biorouter_mcp::knowledge::validate::Severity,
        super::routes::knowledge::CheckModelBody,
        super::routes::knowledge::CheckModelResponse,
        super::routes::knowledge::SetActiveBody,
        super::routes::knowledge::ActiveKbResponse,
        // Issue #56 DR-18: the knowledge-base tier and the user's control over it.
        biorouter_mcp::knowledge::types::KbTier,
        super::routes::knowledge::KbListEntry,
        super::routes::knowledge::SetKbTierBody,
        super::routes::knowledge::KbTierResponse,
    ))
)]
pub struct ApiDoc;

#[allow(dead_code)] // Used by generate_schema binary
pub fn generate_schema() -> String {
    let api_doc = ApiDoc::openapi();
    serde_json::to_string_pretty(&api_doc).unwrap()
}

/// The decision-supervision routes and shapes, asserted against the generated
/// document, because that is what the TypeScript client is built from. utoipa
/// 4 registers no path and no nested schema by itself: a route missing from
/// `paths(...)` is simply absent from the client, and a schema missing from
/// `components(...)` is a `$ref` to nothing, which the generator does not
/// report.
#[cfg(test)]
mod decision_supervision_contract_tests {
    use serde_json::Value;
    use std::collections::BTreeSet;

    fn spec() -> Value {
        serde_json::from_str(&super::generate_schema()).expect("the spec is JSON")
    }

    /// Every `$ref` under `value`, as the schema name it points at.
    fn references(value: &Value, found: &mut BTreeSet<String>) {
        match value {
            Value::Object(fields) => {
                if let Some(reference) = fields.get("$ref").and_then(Value::as_str) {
                    found.insert(reference.to_owned());
                }
                fields.values().for_each(|value| references(value, found));
            }
            Value::Array(items) => items.iter().for_each(|value| references(value, found)),
            _ => {}
        }
    }

    /// The `$ref`s reachable from `start`, followed through the schemas they
    /// name. A reference that names no schema is returned as an error.
    fn resolve_all(spec: &Value, start: &Value) -> Result<BTreeSet<String>, String> {
        let schemas = &spec["components"]["schemas"];
        let mut seen = BTreeSet::new();
        let mut queue = BTreeSet::new();
        references(start, &mut queue);
        while let Some(reference) = queue.pop_first() {
            let Some(name) = reference.strip_prefix("#/components/schemas/") else {
                return Err(format!("{reference} is not a component reference"));
            };
            if !seen.insert(name.to_owned()) {
                continue;
            }
            let schema = &schemas[name];
            if schema.is_null() {
                return Err(format!("{reference} names no schema"));
            }
            references(schema, &mut queue);
        }
        Ok(seen)
    }

    #[test]
    fn the_phase_gate_and_install_routes_are_in_the_spec_and_resolve() {
        let spec = spec();
        for (path, method, tag, body, answer) in [
            (
                "/sessions/{session_id}/phase-gates/{phase_id}",
                "put",
                "workspace",
                // DR-33: the gate (`PhaseGateSpec`, flattened in) plus the
                // person's confirmation of a lowering beside it.
                Some("PhaseGateWrite"),
                ("200", "PhaseGateResponse"),
            ),
            (
                "/sessions/{session_id}/phase-gates/{phase_id}",
                "delete",
                "workspace",
                None,
                ("200", "PhaseGateResponse"),
            ),
            (
                "/sessions/{session_id}/phase-gates/{phase_id}/decision",
                "post",
                "workspace",
                Some("PhaseGateDecisionRequest"),
                ("200", "PhaseGateResponse"),
            ),
            (
                "/decisions/models/install",
                "get",
                "decisions",
                None,
                ("200", "DecisionInstallStatus"),
            ),
            (
                "/decisions/models/install",
                "post",
                "decisions",
                Some("DecisionInstallRequest"),
                ("202", "DecisionInstallStatus"),
            ),
        ] {
            let operation = &spec["paths"][path][method];
            assert!(
                operation.is_object(),
                "{} {path} is not in the spec",
                method.to_uppercase()
            );
            assert_eq!(
                operation["tags"],
                serde_json::json!([tag]),
                "{} {path} has the wrong tag",
                method.to_uppercase()
            );
            if let Some(body) = body {
                assert_eq!(
                    operation["requestBody"]["content"]["application/json"]["schema"]["$ref"],
                    format!("#/components/schemas/{body}"),
                    "{} {path} does not take {body}",
                    method.to_uppercase()
                );
            }
            let (status, schema) = answer;
            assert_eq!(
                operation["responses"][status]["content"]["application/json"]["schema"]["$ref"],
                format!("#/components/schemas/{schema}"),
                "{} {path} does not answer {status} with {schema}",
                method.to_uppercase()
            );
            if let Err(dangling) = resolve_all(&spec, operation) {
                panic!("{} {path}: {dangling}", method.to_uppercase());
            }
        }
    }

    #[test]
    fn the_schemas_the_changed_shapes_name_are_registered() {
        let spec = spec();
        // Reached from a field rather than from a route body, so only the
        // components list puts them in the document.
        for (owner, name) in [
            ("MonitorCriterion", "MonitorDirection"),
            ("MonitorCriterion", "MonitorOwner"),
            ("PhaseGateSnapshot", "GateOwner"),
            ("PhaseGateSnapshot", "PersonGateAction"),
            ("PhaseGateSnapshot", "GateJudge"),
            ("PhaseGateSnapshot", "GateJudgeKind"),
            ("Workflow", "WorkflowPlan"),
            ("Workflow", "WorkflowPhase"),
            ("Workflow", "WorkflowGate"),
            ("Workflow", "DecisionSettings"),
        ] {
            let reached = resolve_all(&spec, &spec["components"]["schemas"][owner])
                .unwrap_or_else(|dangling| panic!("{owner}: {dangling}"));
            assert!(reached.contains(name), "{owner} does not reach {name}");
        }
    }

    #[test]
    fn a_below_threshold_is_a_reference_to_threshold() {
        let spec = spec();
        let below = spec["components"]["schemas"]["Threshold"]["oneOf"]
            .as_array()
            .expect("Threshold is a oneOf")
            .iter()
            .find_map(|variant| variant["properties"].get("below"))
            .expect("Threshold has a below variant");
        assert_eq!(below["$ref"], "#/components/schemas/Threshold");
    }

    /// Fields an older record or an older daemon leaves out. Each must be in
    /// the schema and not required, or the generated client makes every
    /// caller supply it and rejects an answer without it.
    #[test]
    fn the_new_fields_are_present_and_optional() {
        let spec = spec();
        for (schema, fields) in [
            ("ChunkOutcome", &["billedUsage"][..]),
            ("CancelTurnResponse", &["stopped_subagents"][..]),
            (
                "MonitorCriterion",
                &[
                    "direction",
                    "rearmAbove",
                    "setBy",
                    "setBySession",
                    "inheritedFrom",
                    "applyToSubagents",
                ][..],
            ),
            (
                "PhaseGateSnapshot",
                &[
                    "owner",
                    "questions",
                    "model",
                    "allowUncalibrated",
                    "lastError",
                    "personDecision",
                    "retriesGranted",
                    "needsPerson",
                    "holds",
                    "lastJudge",
                ][..],
            ),
            ("PhaseSnapshot", &["heldBy"][..]),
            ("Workflow", &["decision_settings", "orchestration_plan"][..]),
        ] {
            let schema_value = &spec["components"]["schemas"][schema];
            let required: BTreeSet<&str> = schema_value["required"]
                .as_array()
                .map(|names| names.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            for field in fields {
                assert!(
                    schema_value["properties"].get(*field).is_some(),
                    "{schema}.{field} is not in the spec"
                );
                assert!(
                    !required.contains(field),
                    "{schema}.{field} is required, so older records and daemons fail the client"
                );
            }
        }
    }
}
