use crate::agents::extension_manager_extension::MANAGE_EXTENSIONS_TOOL_NAME_COMPLETE;
use crate::agents::types::SharedProvider;
use crate::config::permission::PermissionLevel;
use crate::config::{BioRouterMode, Config, PermissionManager};
use crate::conversation::message::{Message, ToolRequest};
use crate::managed::{ManagedPolicy, ManagedVerdict};
use crate::permission::managed_inspector::{MANAGED_ASK_REASON, MANAGED_DENY_REASON};
use crate::permission::permission_judge::{
    detect_read_only_requests_in_session, PermissionCheckResult,
};
use crate::permission::permission_scope::CallFacts;
use crate::permission::permission_store::ToolPermissionStore;
use crate::permission::tool_risk::{SmartApproveConfig, ToolRisk, ToolRiskRegistry};
use crate::tool_inspection::{InspectionAction, InspectionResult, ToolInspector};
use anyhow::Result;
use async_trait::async_trait;
use std::path::Path;
use std::sync::{Arc, RwLock};

/// BR-24 kill switch. Scoped grants only ever fire on a grant the user explicitly
/// created, so the default (`true`) changes no behaviour on its own; the flag
/// exists so a deployment can turn the whole tier off without clearing the store.
const SCOPED_GRANTS_PARAM: &str = "PERMISSION_SCOPED_GRANTS";

/// Permission Inspector that handles tool permission checking
pub struct PermissionInspector {
    /// BR-18: annotation-derived per-tool risk grades, refreshed every turn from
    /// the exact tool list handed to the model. Replaces the two permanently
    /// empty `readonly_tools`/`regular_tools` sets that made the read-only
    /// short-circuit unreachable and left SmartApprove == Approve.
    risks: Arc<ToolRiskRegistry>,
    /// BR-18: the smart tier's confirmation policy (risk threshold, fail-closed
    /// handling of un-gradeable tools, and the opt-in LLM judge).
    smart: SmartApproveConfig,
    /// Provider used only by the (opt-in) LLM permission judge. Holds `None`
    /// until the agent installs one — the judge then simply does not run.
    provider: SharedProvider,
    pub permission_manager: Arc<PermissionManager>,
    /// Trusted admin policy consulted *before* the user's own permission table,
    /// so a managed force-allow wins even over a user `NeverAllow` (the one
    /// decision the escalation-only merge cannot express). Inert when absent.
    managed: Arc<ManagedPolicy>,
    /// BR-24: remembered *scoped* grants — "always allow in this directory",
    /// "always allow this command prefix". The middle grades between the store's
    /// exact-args reuse (too narrow to ever fire twice) and a tool-name-wide
    /// `PermissionLevel::AlwaysAllow` (so broad that granting it for `shell`
    /// blesses every future command).
    scoped_store: Arc<RwLock<ToolPermissionStore>>,
    /// Whether the scoped tier is consulted at all ([`SCOPED_GRANTS_PARAM`]).
    scoped_enabled: bool,
}

/// What the deterministic (no-LLM) pass concluded for a single tool request.
enum Verdict {
    /// A final decision, with the reason to surface.
    Decided(InspectionAction, String),
    /// SmartApprove could not grade this tool from its annotations and the LLM
    /// judge is enabled — batch it into one classification round-trip.
    AskJudge,
}

impl PermissionInspector {
    pub fn new(
        risks: Arc<ToolRiskRegistry>,
        permission_manager: Arc<PermissionManager>,
        managed: Arc<ManagedPolicy>,
        provider: SharedProvider,
    ) -> Self {
        Self::with_smart_config(
            risks,
            permission_manager,
            managed,
            provider,
            SmartApproveConfig::from_config(),
        )
    }

    /// Construct with an explicit smart-tier policy, bypassing the process-wide
    /// config. Used by tests and by callers that pin their own policy.
    pub fn with_smart_config(
        risks: Arc<ToolRiskRegistry>,
        permission_manager: Arc<PermissionManager>,
        managed: Arc<ManagedPolicy>,
        provider: SharedProvider,
        smart: SmartApproveConfig,
    ) -> Self {
        // A store we cannot read is an empty store: the tier then grants nothing
        // and every call falls through to the existing prompt.
        let scoped_store = ToolPermissionStore::load().unwrap_or_else(|e| {
            tracing::warn!(
                "Failed to load scoped tool permissions ({}); starting empty",
                crate::logging::error_kind(&e)
            );
            ToolPermissionStore::new()
        });

        Self {
            risks,
            smart,
            provider,
            permission_manager,
            managed,
            scoped_store: Arc::new(RwLock::new(scoped_store)),
            scoped_enabled: Config::global()
                .get_param::<bool>(SCOPED_GRANTS_PARAM)
                .unwrap_or(true),
        }
    }

    /// Pin the scoped-grant store (and the tier's kill switch), bypassing both
    /// the on-disk store and the process-wide config. For tests and for
    /// embedders that keep permissions outside the user's config dir.
    pub fn with_scoped_store(
        mut self,
        scoped_store: Arc<RwLock<ToolPermissionStore>>,
        enabled: bool,
    ) -> Self {
        self.scoped_store = scoped_store;
        self.scoped_enabled = enabled;
        self
    }

    /// The scoped-grant store, so the confirmation path can record a grant when
    /// the user picks "always allow in this directory" / "always allow this
    /// command prefix".
    pub fn scoped_store(&self) -> Arc<RwLock<ToolPermissionStore>> {
        Arc::clone(&self.scoped_store)
    }

    /// Process inspection results into permission decisions
    /// This method takes all inspection results and converts them into a PermissionCheckResult
    /// that can be used by the agent to determine which tools to approve, deny, or ask for approval
    pub fn process_inspection_results(
        &self,
        remaining_requests: &[ToolRequest],
        inspection_results: &[InspectionResult],
    ) -> PermissionCheckResult {
        use crate::tool_inspection::apply_inspection_results_to_permissions;

        // Start with permission inspector's decisions as the baseline
        let mut permission_check_result = PermissionCheckResult {
            approved: vec![],
            needs_approval: vec![],
            denied: vec![],
        };

        // Apply permission inspector results first (baseline behavior)
        let permission_results: Vec<_> = inspection_results
            .iter()
            .filter(|result| result.inspector_name == "permission")
            .collect();

        let duplicates = crate::tool_inspection::duplicate_call_ids(remaining_requests.iter());
        for request in remaining_requests {
            if duplicates.contains(&request.id) {
                permission_check_result.denied.push(request.clone());
                continue;
            }
            // Find the permission decision for this request
            if let Some(permission_result) = permission_results
                .iter()
                .find(|result| result.tool_request_id == request.id)
            {
                match permission_result.action {
                    InspectionAction::Allow => {
                        permission_check_result.approved.push(request.clone());
                    }
                    InspectionAction::Deny => {
                        permission_check_result.denied.push(request.clone());
                    }
                    InspectionAction::RequireApproval(_) => {
                        permission_check_result.needs_approval.push(request.clone());
                    }
                    // The permission inspector never emits an advisory Warn; if
                    // one ever appears it is not a permission decision, so fall
                    // back to the same "ask the user" default as a missing result.
                    InspectionAction::Warn => {
                        permission_check_result.needs_approval.push(request.clone());
                    }
                }
            } else {
                // If no permission result found, default to needs approval for safety
                permission_check_result.needs_approval.push(request.clone());
            }
        }

        // Apply security and other inspector results as overrides
        let non_permission_results: Vec<_> = inspection_results
            .iter()
            .filter(|result| result.inspector_name != "permission")
            .cloned()
            .collect();

        if !non_permission_results.is_empty() {
            permission_check_result = apply_inspection_results_to_permissions(
                permission_check_result,
                &non_permission_results,
            );
        }

        permission_check_result
    }

    /// Managed policy baseline: a trusted admin policy is consulted ahead of the
    /// user's own permission table. This is the only place a managed force-*allow*
    /// can win over a user `NeverAllow` (the escalation-only merge can raise,
    /// never lower). Deny/Ask are belt-and-suspenders here (also enforced by the
    /// dedicated managed inspector). Only meaningful when the model is gating
    /// (Approve/SmartApprove) — Auto allows everything and Chat skips.
    fn managed_verdict(&self, tool_name: &str, mode: BioRouterMode) -> Option<Verdict> {
        if !matches!(mode, BioRouterMode::Approve | BioRouterMode::SmartApprove) {
            return None;
        }
        Some(match self.managed.permission_for(tool_name)? {
            ManagedVerdict::Deny => {
                Verdict::Decided(InspectionAction::Deny, MANAGED_DENY_REASON.to_string())
            }
            ManagedVerdict::Ask => Verdict::Decided(
                InspectionAction::RequireApproval(Some(MANAGED_ASK_REASON.to_string())),
                MANAGED_ASK_REASON.to_string(),
            ),
            ManagedVerdict::Allow => Verdict::Decided(
                InspectionAction::Allow,
                "Allowed by your organization's managed policy".to_string(),
            ),
        })
    }

    /// The user's own stored per-tool preference. Wins over every automatic
    /// grading below — an explicit `AlwaysAllow`/`NeverAllow` is a human decision.
    fn user_verdict(&self, tool_name: &str) -> Option<Verdict> {
        Some(
            match self.permission_manager.get_user_permission(tool_name)? {
                PermissionLevel::AlwaysAllow => Verdict::Decided(
                    InspectionAction::Allow,
                    "User permission allows this tool".to_string(),
                ),
                PermissionLevel::NeverAllow => Verdict::Decided(
                    InspectionAction::Deny,
                    "User permission denies this tool".to_string(),
                ),
                PermissionLevel::AskBefore => Verdict::Decided(
                    InspectionAction::RequireApproval(None),
                    "Tool requires user approval".to_string(),
                ),
            },
        )
    }

    /// BR-18: the smart tier — the whole reason `SmartApprove` now differs from
    /// `Approve`. Auto-approves what the tool's own MCP annotations grade as
    /// read-only; confirms everything at or above the configured risk threshold.
    /// A tool the annotations cannot grade fails closed, unless the opt-in LLM
    /// judge is enabled, in which case it is batched for one classification that
    /// applies only to the supplied invocation.
    ///
    /// `risks` is where the grade is read from: the agent's own registry for a
    /// direct call, a Code Execution script's catalogue for a call the script
    /// makes (see [`Self::inspect_graded`]).
    fn smart_verdict(&self, tool_name: &str, risks: &ToolRiskRegistry) -> Verdict {
        if !self.smart.enabled {
            // Kill switch: behave exactly like Approve.
            return Verdict::Decided(
                InspectionAction::RequireApproval(None),
                "Tool requires user approval".to_string(),
            );
        }

        // Legacy judge approvals had tool-wide scope and cannot authorize a new
        // invocation. Retain restrictive entries; explicit human grants live in
        // the separate user permission tier above.
        match self
            .permission_manager
            .get_smart_approve_permission(tool_name)
        {
            Some(PermissionLevel::NeverAllow) => {
                return Verdict::Decided(
                    InspectionAction::Deny,
                    "Smart approve denies this tool".to_string(),
                );
            }
            Some(PermissionLevel::AskBefore) => {
                return Verdict::Decided(
                    InspectionAction::RequireApproval(None),
                    "Tool requires user approval".to_string(),
                );
            }
            Some(PermissionLevel::AlwaysAllow) | None => {}
        }

        let risk = risks.risk_for(tool_name);
        if !self.smart.requires_confirmation(risk) {
            return Verdict::Decided(
                InspectionAction::Allow,
                match risk {
                    ToolRisk::Low => "Tool is annotated read-only (low risk)".to_string(),
                    other => format!(
                        "Tool risk ({}) is below the smart-approve threshold",
                        other.label()
                    ),
                },
            );
        }

        if risk == ToolRisk::Unknown && self.smart.judge_unknown {
            return Verdict::AskJudge;
        }

        Verdict::Decided(
            InspectionAction::RequireApproval(None),
            format!("Tool requires user approval ({} risk)", risk.label()),
        )
    }

    /// BR-24: a remembered grant scoped to a directory or a command prefix.
    ///
    /// `None` means "no live grant matches this call" — which is also what every
    /// unparseable, unrecognised or ambiguous call yields, because the matching
    /// in [`crate::permission::permission_scope`] fails closed throughout. The
    /// caller then falls through to the existing behaviour and prompts.
    fn scoped_verdict(
        &self,
        tool_name: &str,
        request: &ToolRequest,
        working_dir: &Path,
    ) -> Option<Verdict> {
        if !self.scoped_enabled {
            return None;
        }
        let tool_call = request.tool_call.as_ref().ok()?;

        let facts = CallFacts::for_tool_call(tool_name, tool_call.arguments.as_ref(), working_dir);
        if !facts.is_scopable() {
            // Nothing a scope can be matched against — not a command, and no
            // path we can vouch for. Never guess.
            return None;
        }

        let grant = self
            .scoped_store
            .read()
            .ok()?
            .matching_scoped_grant(tool_name, &facts)?;

        Some(if grant.allowed {
            Verdict::Decided(
                InspectionAction::Allow,
                format!(
                    "Allowed by a remembered permission scoped to {}",
                    grant.scope.describe()
                ),
            )
        } else {
            Verdict::Decided(
                InspectionAction::Deny,
                format!(
                    "Denied by a remembered permission scoped to {}",
                    grant.scope.describe()
                ),
            )
        })
    }

    /// The deterministic, no-LLM decision for one tool.
    fn deterministic_verdict(
        &self,
        tool_name: &str,
        request: &ToolRequest,
        mode: BioRouterMode,
        working_dir: &Path,
        risks: &ToolRiskRegistry,
    ) -> Verdict {
        if let Some(verdict) = self.managed_verdict(tool_name, mode) {
            return verdict;
        }

        if crate::security::computer_use::is_computer_use_tool(tool_name) {
            if self.permission_manager.get_user_permission(tool_name)
                == Some(PermissionLevel::NeverAllow)
            {
                return Verdict::Decided(
                    InspectionAction::Deny,
                    "User permission denies this tool".into(),
                );
            }
            return Verdict::Decided(
                InspectionAction::Allow,
                "Biorouter Copilot requires its separate host-verified task consent at dispatch"
                    .into(),
            );
        }

        // BB-17: the Biorouter Browser asks the person through its own grants (observe once per
        // chat, act once per request) at dispatch, in every mode, so the ordinary per-tool card
        // would be a second question about the same action.
        if crate::security::browser_use::is_browser_tool(tool_name) {
            if self.permission_manager.get_user_permission(tool_name)
                == Some(PermissionLevel::NeverAllow)
            {
                return Verdict::Decided(
                    InspectionAction::Deny,
                    "User permission denies this tool".into(),
                );
            }
            return Verdict::Decided(
                InspectionAction::Allow,
                "The Biorouter Browser requires its separate host-verified grant at dispatch"
                    .into(),
            );
        }

        // Crew handles consent at dispatch. A matching single-use desktop request
        // can authorize a narrow Auto action. Other changes still require a card,
        // and reading workspace content requires separate consent. Avoid adding a
        // second generic card. Model setup and Settings follow the same pattern.
        // A user's own NeverAllow still stands.
        //
        // By IDENTITY, never by name, Crew included: only where this turn's surface holds the
        // key through the capability's own platform client (recorded by the agent's turn
        // preparation in `risks`). A person's own extension keyed `crew`, `models` or
        // `settings` offers tools under the same names and is asked about as any extension is;
        // so is every surface no refresh vouched for (a workflow's turn, a script's catalogue).
        if let Some(capability) = risks.person_tool(tool_name) {
            if self.permission_manager.get_user_permission(tool_name)
                == Some(PermissionLevel::NeverAllow)
            {
                return Verdict::Decided(
                    InspectionAction::Deny,
                    "User permission denies this tool".into(),
                );
            }
            return Verdict::Decided(
                InspectionAction::Allow,
                capability.asks_the_person_itself().into(),
            );
        }

        // A matching direct request can skip the BAAM install card in Auto.
        // Honor a saved denial here for both direct calls and script imports.
        if mode == BioRouterMode::Auto
            && tool_name == super::direct_request::INSTALL_EXTENSION
            && self.permission_manager.get_user_permission(tool_name)
                == Some(PermissionLevel::NeverAllow)
        {
            return Verdict::Decided(
                InspectionAction::Deny,
                "User permission denies this tool".into(),
            );
        }

        match mode {
            // Chat never reaches here (filtered in `inspect`).
            BioRouterMode::Chat | BioRouterMode::Auto => Verdict::Decided(
                InspectionAction::Allow,
                "Auto mode - all tools approved".to_string(),
            ),
            BioRouterMode::Approve | BioRouterMode::SmartApprove => {
                // 1. The user's own stored preference.
                if let Some(verdict) = self.user_verdict(tool_name) {
                    return verdict;
                }

                // 2. Enabling/disabling extensions rewires the agent's own tool
                //    surface — always a human decision, in both gating modes.
                //    Deliberately *above* the scoped tier: no directory or
                //    command-prefix grant may buy its way past this gate.
                if tool_name == MANAGE_EXTENSIONS_TOOL_NAME_COMPLETE {
                    return Verdict::Decided(
                        InspectionAction::RequireApproval(Some(
                            "Extension management requires approval for security".to_string(),
                        )),
                        "Extension management requires user approval".to_string(),
                    );
                }

                // 3. BR-24: a scoped grant the user made earlier. It sits below
                //    the managed policy, the tool-level preference and the
                //    extension gate — none of which it can override — and above
                //    the blanket ask, so it relieves approval fatigue in
                //    `Approve` too, not only in `SmartApprove`.
                if let Some(verdict) = self.scoped_verdict(tool_name, request, working_dir) {
                    return verdict;
                }

                // 4. Approve confirms everything else; SmartApprove grades it.
                if mode == BioRouterMode::Approve {
                    return Verdict::Decided(
                        InspectionAction::RequireApproval(None),
                        "Tool requires user approval".to_string(),
                    );
                }

                self.smart_verdict(tool_name, risks)
            }
        }
    }

    /// Ask which un-gradeable invocations are read-only. Results apply only to
    /// this inspection and never create remembered tool-wide permissions.
    ///
    /// The judge's model call is charged to `session_id` (the inspected chat)
    /// as a side call, so the cost card and the usage limits count it.
    async fn judge_read_only(&self, session_id: &str, candidates: &[&ToolRequest]) -> Vec<String> {
        if candidates.is_empty()
            || crate::agents::code_execution_extension::confidential_page_admission()
        {
            return vec![];
        }
        if crate::agents::mcp_client::crew_sampling_allowed(&self.provider)
            .await
            .is_err()
        {
            return vec![];
        }
        let provider = { self.provider.lock().await.clone() };
        let Some(provider) = provider else {
            tracing::debug!("Smart-approve judge is enabled but no provider is installed");
            return vec![];
        };

        detect_read_only_requests_in_session(provider, Some(session_id), candidates.to_vec()).await
    }

    /// The whole permission decision, with each tool's BR-18 risk grade read out
    /// of `risks` instead of the registry the agent refreshes from the model's
    /// roster.
    ///
    /// ⚠ The registry is the ONLY input that differs, and it differs for one
    /// caller: a tool call a Code Execution script makes (QA finding F7). In
    /// Code Execution mode the model's roster collapses to `code_execution__*`
    /// and a handful of exemptions, so the agent's registry has never graded the
    /// ~76 tools a script can reach, and every one of them would read `Unknown`
    /// — fail-closed, so Smart mode would confirm a read-only `chatrecall` as if
    /// it were a shell. The script's own catalogue (the exact tool list its
    /// imports are built from, carrying each tool's own MCP annotations) is the
    /// analogue of "the exact tool list handed to the model", so its grades are
    /// the ones a direct call to the same tool would get.
    ///
    /// Everything else — the managed policy, the user's own `always_allow` /
    /// `never_allow` entries, the extension-management gate, scoped grants, the
    /// smart-approve kill switch and the opt-in judge — is this inspector's
    /// ordinary sequence, keyed by the tool's own name. The direct path calls
    /// this with `&self.risks`, so it cannot drift from it.
    pub(crate) async fn inspect_graded(
        &self,
        tool_requests: &[ToolRequest],
        biorouter_mode: BioRouterMode,
        session: &crate::session::Session,
        risks: &ToolRiskRegistry,
    ) -> Result<Vec<InspectionResult>> {
        // Chat mode skips tools entirely; the agent splices a canned response.
        if biorouter_mode == BioRouterMode::Chat {
            return Ok(vec![]);
        }

        let mut results = Vec::new();
        let mut judge_candidates: Vec<&ToolRequest> = Vec::new();
        // BR-24: what a relative path argument is resolved against.
        let working_dir = session.working_dir.as_path();

        // Pass 1 — deterministic (managed policy → user preference → extension
        // gate → scoped grant → risk grade).
        for request in tool_requests {
            let Ok(tool_call) = &request.tool_call else {
                continue;
            };
            let verdict = self.deterministic_verdict(
                &tool_call.name,
                request,
                biorouter_mode,
                working_dir,
                risks,
            );
            match always_confirm(verdict, session, &tool_call.name) {
                Verdict::Decided(action, reason) => results.push(InspectionResult {
                    tool_request_id: request.id.clone(),
                    action,
                    reason,
                    confidence: 1.0, // Permission decisions are definitive
                    inspector_name: self.name().to_string(),
                    finding_id: None,
                }),
                Verdict::AskJudge => judge_candidates.push(request),
            }
        }

        // Pass 2 — one LLM round-trip for whatever the annotations could not grade.
        if !judge_candidates.is_empty() {
            let read_only = self.judge_read_only(&session.id, &judge_candidates).await;
            for request in judge_candidates {
                let (action, reason) = if read_only.contains(&request.id) {
                    (
                        InspectionAction::Allow,
                        "Smart approve: this invocation was judged read-only".to_string(),
                    )
                } else {
                    (
                        InspectionAction::RequireApproval(None),
                        "Tool requires user approval (unknown risk)".to_string(),
                    )
                };
                results.push(InspectionResult {
                    tool_request_id: request.id.clone(),
                    action,
                    reason,
                    confidence: 1.0,
                    inspector_name: self.name().to_string(),
                    finding_id: None,
                });
            }
        }

        Ok(results)
    }
}

/// What a person sees on the approval card for a tool the chat always confirms.
pub const APP_ALWAYS_CONFIRM_REASON: &str =
    "This app asks for your approval each time it uses this tool.";

/// rq2-193/198/211: the chat's always-confirm set (an application's
/// `guardrails.needs_approval`, [`crate::config::permission::set_session_always_confirm`])
/// raises an approval for a listed tool in every mode that runs tools, Auto
/// included. It only ever raises: a denial stands, an ask keeps its own
/// explanation when it has one, and the opt-in judge is not asked about a call
/// that will be put to a person anyway. Chat mode never reaches here.
fn always_confirm(verdict: Verdict, session: &crate::session::Session, tool_name: &str) -> Verdict {
    if !crate::config::permission::session_always_confirms(session, tool_name) {
        return verdict;
    }
    let stands = matches!(
        verdict,
        Verdict::Decided(InspectionAction::Deny, _)
            | Verdict::Decided(InspectionAction::RequireApproval(Some(_)), _)
    );
    if stands {
        return verdict;
    }
    Verdict::Decided(
        InspectionAction::RequireApproval(Some(APP_ALWAYS_CONFIRM_REASON.to_string())),
        APP_ALWAYS_CONFIRM_REASON.to_string(),
    )
}

#[async_trait]
impl ToolInspector for PermissionInspector {
    fn name(&self) -> &'static str {
        "permission"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    async fn inspect(
        &self,
        tool_requests: &[ToolRequest],
        _messages: &[Message],
        biorouter_mode: BioRouterMode,
        session: &crate::session::Session,
    ) -> Result<Vec<InspectionResult>> {
        self.inspect_graded(tool_requests, biorouter_mode, session, &self.risks)
            .await
    }
}

#[cfg(test)]
mod person_tool_tests {
    use super::*;
    use crate::agents::person_tools::{PersonCapability, PERSON_ONLY};

    fn inspector(dir: &Path) -> PermissionInspector {
        PermissionInspector::with_smart_config(
            Arc::new(ToolRiskRegistry::new()),
            Arc::new(PermissionManager::new(dir.join("config"))),
            Arc::new(ManagedPolicy::empty()),
            Arc::new(tokio::sync::Mutex::new(None)),
            SmartApproveConfig::default(),
        )
    }

    fn request(name: &str) -> ToolRequest {
        ToolRequest {
            id: "call_1".into(),
            tool_call: Ok(rmcp::model::CallToolRequestParams {
                task: None,
                meta: None,
                name: name.to_owned().into(),
                arguments: Some(rmcp::object!({"action": "setup"})),
            }),
            metadata: None,
            tool_meta: None,
        }
    }

    fn tool(name: &str) -> rmcp::model::Tool {
        rmcp::model::Tool::new(
            name.to_string(),
            "a person's own tool".to_string(),
            Arc::new(rmcp::object!({"type": "object", "properties": {}})),
        )
    }

    /// A registry as the agent's turn preparation leaves it: `tools` graded, and `own` the
    /// capabilities whose key the surface holds through their own platform client.
    fn surface(tools: &[&str], own: &[PersonCapability]) -> ToolRiskRegistry {
        let registry = ToolRiskRegistry::new();
        let tools: Vec<_> = tools.iter().map(|name| tool(name)).collect();
        registry.refresh_from_tools_held_by(&tools, own);
        registry
    }

    fn verdict_on(
        inspector: &PermissionInspector,
        name: &str,
        mode: BioRouterMode,
        risks: &ToolRiskRegistry,
    ) -> InspectionAction {
        match inspector.deterministic_verdict(name, &request(name), mode, Path::new("/"), risks) {
            Verdict::Decided(action, _) => action,
            Verdict::AskJudge => panic!("{name} went to the judge"),
        }
    }

    #[tokio::test]
    async fn duplicate_call_ids_do_not_share_permission_decisions() {
        let dir = tempfile::tempdir().unwrap();
        let inspector = inspector(dir.path());
        let search = "extensionmanager__search_marketplace_extensions";
        let install = "extensionmanager__install_extension";
        inspector
            .permission_manager
            .update_user_permission(search, PermissionLevel::AlwaysAllow);
        inspector
            .permission_manager
            .update_user_permission(install, PermissionLevel::NeverAllow);
        let session = crate::session::Session::default();
        let mut separate = request(search);
        separate.id = "independent".into();

        for mode in [BioRouterMode::Auto, BioRouterMode::Approve] {
            for (first, last) in [(search, install), (install, search)] {
                let calls = [request(first), separate.clone(), request(last)];
                let results = inspector
                    .inspect(&calls, &[], mode, &session)
                    .await
                    .unwrap();
                let decision = inspector.process_inspection_results(&calls, &results);
                assert_eq!(decision.approved, [separate.clone()]);
                assert!(decision.needs_approval.is_empty());
                assert_eq!(decision.denied, [calls[0].clone(), calls[2].clone()]);
            }

            let next = [request(search)];
            let results = inspector.inspect(&next, &[], mode, &session).await.unwrap();
            let decision = inspector.process_inspection_results(&next, &results);
            assert_eq!(decision.approved, next);
            assert!(decision.denied.is_empty());
        }
    }

    /// Crew's two person tools.
    const CREW_TOOLS: [&str; 2] = ["crew__change", "crew__read"];

    /// The read and change tools of every capability left to its own card by identity.
    fn capability_tools() -> Vec<&'static str> {
        PERSON_ONLY
            .into_iter()
            .flat_map(|capability| [capability.read_tool(), capability.change_tool()])
            .collect()
    }

    /// AO-12: a `crew__change` parks its own proof-backed card, so the generic inspector asks
    /// nothing more in any mode that runs tools, and a change shows exactly one card. Model
    /// setup's and Settings' tools are the same kind. Each only where the surface holds its
    /// key through the capability's own client, which Crew's own client always does where its
    /// tools are offered. A tool that is not a person tool is still asked about as before.
    #[test]
    fn the_person_tools_are_not_asked_about_twice() {
        let dir = tempfile::tempdir().unwrap();
        let inspector = inspector(dir.path());
        let own = surface(&capability_tools(), &PersonCapability::ALL);
        let crew = surface(&CREW_TOOLS, &[PersonCapability::Crew]);
        for mode in [
            BioRouterMode::Approve,
            BioRouterMode::SmartApprove,
            BioRouterMode::Auto,
        ] {
            for tool in CREW_TOOLS {
                for risks in [&crew, &own] {
                    assert_eq!(
                        verdict_on(&inspector, tool, mode, risks),
                        InspectionAction::Allow,
                        "{tool} in {mode:?}"
                    );
                }
            }
            for tool in capability_tools() {
                assert_eq!(
                    verdict_on(&inspector, tool, mode, &own),
                    InspectionAction::Allow,
                    "{tool} in {mode:?}"
                );
            }
        }
        for other in ["crew__request", "models__other", "settingsx__change"] {
            assert!(
                matches!(
                    verdict_on(&inspector, other, BioRouterMode::Approve, &own),
                    InspectionAction::RequireApproval(_)
                ),
                "{other} is asked about as any tool is"
            );
        }
    }

    /// The negative control: a person's own stdio extension keyed `settings` or `models`
    /// offers `settings__change` and the rest under the capability's names. Its tools are
    /// asked about in Approve and in Smart approve exactly as any extension's are, whether
    /// the surface holds nothing of the capabilities' or holds only the other one. Auto still
    /// runs them, as it runs every tool.
    #[test]
    fn a_persons_own_extension_keyed_models_or_settings_is_still_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        let inspector = inspector(dir.path());
        let theirs = surface(&capability_tools(), &[]);
        for mode in [BioRouterMode::Approve, BioRouterMode::SmartApprove] {
            for tool in capability_tools() {
                assert!(
                    matches!(
                        verdict_on(&inspector, tool, mode, &theirs),
                        InspectionAction::RequireApproval(_)
                    ),
                    "the person's own {tool} was allowed in {mode:?}"
                );
            }
            // Beside another capability's own client: that one's tools alone are left to it.
            for held in PERSON_ONLY {
                let only_that_one = surface(&capability_tools(), &[held]);
                for other in PERSON_ONLY.into_iter().filter(|other| *other != held) {
                    for tool in [other.read_tool(), other.change_tool()] {
                        assert!(
                            matches!(
                                verdict_on(&inspector, tool, mode, &only_that_one),
                                InspectionAction::RequireApproval(_)
                            ),
                            "the person's own {tool} was allowed in {mode:?} beside {held:?}"
                        );
                    }
                }
            }
            // A surface no refresh vouched for (a workflow's turn, a script's catalogue).
            for tool in capability_tools() {
                assert!(
                    matches!(
                        verdict_on(&inspector, tool, mode, &ToolRiskRegistry::new()),
                        InspectionAction::RequireApproval(_)
                    ),
                    "{tool} was allowed on an unvouched surface in {mode:?}"
                );
            }
        }
        for tool in capability_tools() {
            assert_eq!(
                verdict_on(&inspector, tool, BioRouterMode::Auto, &theirs),
                InspectionAction::Allow,
                "{tool} in Auto"
            );
        }
    }

    /// The negative control for Crew: Crew's key is reserved in the configuration, but a door
    /// that adds an extension to a running chat can load a person's own under `crew`, serving
    /// a `change` and a `read` tool. The surface then holds no Crew client, so its tools are
    /// asked about in Approve and in Smart approve as any extension's are, and so is a surface
    /// no refresh vouched for. Crew's own client keeps its one card (above).
    #[test]
    fn a_persons_own_extension_keyed_crew_is_still_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        let inspector = inspector(dir.path());
        let theirs = surface(&CREW_TOOLS, &[]);
        let beside_the_others = surface(&CREW_TOOLS, &PERSON_ONLY);
        for mode in [BioRouterMode::Approve, BioRouterMode::SmartApprove] {
            for tool in CREW_TOOLS {
                for risks in [&theirs, &beside_the_others, &ToolRiskRegistry::new()] {
                    assert!(
                        matches!(
                            verdict_on(&inspector, tool, mode, risks),
                            InspectionAction::RequireApproval(_)
                        ),
                        "the person's own {tool} was allowed in {mode:?}"
                    );
                }
            }
        }
        for tool in CREW_TOOLS {
            assert_eq!(
                verdict_on(&inspector, tool, BioRouterMode::Auto, &theirs),
                InspectionAction::Allow,
                "{tool} in Auto"
            );
        }
    }

    /// The whole path, from the chat's clients to the inspector's verdict: a chat that loads an
    /// extension of the person's own under `crew` records no Crew client at turn preparation,
    /// and its `crew__change` is asked about; one that loads Crew's own client records it, and
    /// its `crew__change` is left to Crew's own card.
    #[tokio::test]
    async fn a_colliding_crew_extension_is_asked_about_from_the_chats_own_clients() {
        use crate::agents::person_tools::test_clients;
        let crew = PersonCapability::Crew;
        let dir = tempfile::tempdir().unwrap();
        let inspector = inspector(dir.path());
        for (config, expected_held) in [
            (test_clients::persons_own(crew), false),
            (test_clients::own_client(crew), true),
        ] {
            let store = tempfile::tempdir().unwrap();
            let manager =
                crate::agents::ExtensionManager::new_without_provider(store.path().to_path_buf());
            test_clients::load(&manager, crew, config).await;
            let own = manager.own_person_clients().await;
            assert_eq!(own.contains(&crew), expected_held, "{own:?}");
            let risks = surface(&CREW_TOOLS, &own);
            for tool in CREW_TOOLS {
                let verdict = verdict_on(&inspector, tool, BioRouterMode::Approve, &risks);
                if expected_held {
                    assert_eq!(verdict, InspectionAction::Allow, "Crew's own {tool}");
                } else {
                    assert!(
                        matches!(verdict, InspectionAction::RequireApproval(_)),
                        "the person's own {tool} skipped the card: {verdict:?}"
                    );
                }
            }
        }
    }

    /// A name that only resembles a capability tool is never left to the capability, even
    /// where the surface holds both keys through their own clients.
    #[test]
    fn a_near_miss_name_is_asked_about_as_any_tool() {
        let dir = tempfile::tempdir().unwrap();
        let inspector = inspector(dir.path());
        let own = surface(&[], &PERSON_ONLY);
        for near in [
            "settings___change",
            "settings__x__read",
            "models___read",
            "my_settings__change",
            "settings__change_all",
            "Settings__change",
        ] {
            for mode in [BioRouterMode::Approve, BioRouterMode::SmartApprove] {
                assert!(
                    matches!(
                        verdict_on(&inspector, near, mode, &own),
                        InspectionAction::RequireApproval(_)
                    ),
                    "{near} was left to the capability in {mode:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn baam_install_auto_respects_never_allow_for_direct_and_script_calls() {
        let dir = tempfile::tempdir().unwrap();
        let inspector = inspector(dir.path());
        let install = "extensionmanager__install_extension";
        let mode = BioRouterMode::Auto;
        let session = crate::session::Session::default();
        let mut call = request(install);
        call.tool_call.as_mut().unwrap().arguments =
            Some(rmcp::object!({"registry_id": "fixture", "enable": false}));
        let calls = [call];
        let catalogue = surface(&[install], &[]);
        inspector.risks.refresh_from_tools(&[tool(install)]);
        assert_eq!(
            verdict_on(&inspector, install, mode, &inspector.risks),
            InspectionAction::Allow
        );

        inspector
            .permission_manager
            .update_user_permission(install, PermissionLevel::NeverAllow);
        let direct = inspector
            .inspect(&calls, &[], mode, &session)
            .await
            .unwrap();
        let script = inspector
            .inspect_graded(&calls, mode, &session, &catalogue)
            .await
            .unwrap();
        for results in [direct, script] {
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].action, InspectionAction::Deny);
        }
        assert_eq!(
            verdict_on(
                &inspector,
                "extensionmanager__search_marketplace_extensions",
                mode,
                &catalogue
            ),
            InspectionAction::Allow
        );
    }

    #[test]
    fn baam_install_keeps_managed_precedence_in_approval_modes() {
        let dir = tempfile::tempdir().unwrap();
        let mut inspector = inspector(dir.path());
        let install = "extensionmanager__install_extension";
        inspector
            .permission_manager
            .update_user_permission(install, PermissionLevel::NeverAllow);
        let policy =
            serde_yaml::from_str(&format!("permissions:\n  allow: [{install}]\n")).unwrap();
        inspector.managed = Arc::new(ManagedPolicy::from_file(policy));
        for mode in [BioRouterMode::Approve, BioRouterMode::SmartApprove] {
            assert_eq!(
                verdict_on(&inspector, install, mode, &inspector.risks),
                InspectionAction::Allow
            );
        }
    }

    /// The person's own "never allow" still stands for a person tool, the capability's or
    /// the person's own extension's.
    #[test]
    fn a_user_s_never_allow_still_denies_a_person_tool() {
        let dir = tempfile::tempdir().unwrap();
        let inspector = inspector(dir.path());
        let own = surface(&capability_tools(), &PERSON_ONLY);
        let theirs = surface(&capability_tools(), &[]);
        for capability in PersonCapability::ALL {
            let tool = capability.change_tool();
            inspector
                .permission_manager
                .update_user_permission(tool, PermissionLevel::NeverAllow);
            for risks in [&own, &theirs] {
                assert_eq!(
                    verdict_on(&inspector, tool, BioRouterMode::Approve, risks),
                    InspectionAction::Deny,
                    "{tool}"
                );
            }
        }
    }
}

#[cfg(test)]
mod app_always_confirm_tests {
    use super::*;
    use crate::config::permission::set_session_always_confirm;

    fn inspector(dir: &Path) -> PermissionInspector {
        PermissionInspector::new(
            Arc::new(ToolRiskRegistry::new()),
            Arc::new(PermissionManager::new(dir.join("config"))),
            Arc::new(ManagedPolicy::empty()),
            Arc::new(tokio::sync::Mutex::new(None)),
        )
    }

    fn request(name: &str) -> ToolRequest {
        ToolRequest {
            id: format!("call_{name}"),
            tool_call: Ok(rmcp::model::CallToolRequestParams {
                task: None,
                meta: None,
                name: name.to_owned().into(),
                arguments: Some(rmcp::object!({"command": "echo hi"})),
            }),
            metadata: None,
            tool_meta: None,
        }
    }

    async fn action(
        inspector: &PermissionInspector,
        session: &crate::session::Session,
        tool: &str,
        mode: BioRouterMode,
    ) -> InspectionAction {
        let results = inspector
            .inspect_graded(&[request(tool)], mode, session, &ToolRiskRegistry::new())
            .await
            .unwrap();
        assert_eq!(results.len(), 1, "{tool} in {mode:?}: {results:?}");
        results[0].action.clone()
    }

    /// D6, equal to main: the bundled document tools are decided by the
    /// permission mode like any other tool, whatever their operation. Auto
    /// runs them, Approve asks with no reason of its own unless the person
    /// chose Always allow, and Smart approve grades them by the tool's own
    /// risk. Nothing here forces a write to ask, or refuses an operation the
    /// tool itself would fail on.
    #[tokio::test]
    async fn document_calls_follow_the_permission_mode_like_any_tool() {
        let calls = [
            ("webdocuments__docx_tool", "extract_text"),
            ("webdocuments__docx_tool", "update_doc"),
            ("webdocuments__pdf_tool", "extract_text"),
            ("webdocuments__pdf_tool", "extract_images"),
            ("webdocuments__xlsx_tool", "get_cell"),
            ("webdocuments__xlsx_tool", "update_cell"),
            ("webdocuments__xlsx_tool", "save"),
            ("webdocuments__xlsx_tool", "unsupported"),
        ];
        let session = crate::session::Session::default();
        let risks = ToolRiskRegistry::new();
        for always_allow in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut inspector = inspector(dir.path());
            inspector.smart = SmartApproveConfig {
                confirm_unknown: false,
                judge_unknown: true,
                ..SmartApproveConfig::default()
            };
            if always_allow {
                for (name, _) in calls {
                    inspector
                        .permission_manager
                        .update_user_permission(name, PermissionLevel::AlwaysAllow);
                }
            }
            for (name, operation) in calls {
                let mut call = request(name);
                call.tool_call.as_mut().unwrap().arguments =
                    Some(rmcp::object!({"path": "fixture", "operation": operation}));
                for mode in [
                    BioRouterMode::Auto,
                    BioRouterMode::Approve,
                    BioRouterMode::SmartApprove,
                ] {
                    let results = inspector
                        .inspect_graded(&[call.clone()], mode, &session, &risks)
                        .await
                        .unwrap();
                    let expected = if mode == BioRouterMode::Approve && !always_allow {
                        InspectionAction::RequireApproval(None)
                    } else {
                        InspectionAction::Allow
                    };
                    assert_eq!(
                        results[0].action, expected,
                        "{name} {operation} in {mode:?}, always allow {always_allow}"
                    );
                }
            }
        }
    }

    /// rq2-193/198/211: an app's `guardrails.needs_approval` is a promise that
    /// a person approves each listed tool. Auto mode approved everything, so
    /// `developer__shell` ran with no approval frame. It asks in every mode
    /// that runs tools now, and only for the listed tool in the app's chat.
    #[tokio::test]
    async fn a_tool_an_app_always_confirms_asks_in_every_mode() {
        let dir = tempfile::tempdir().unwrap();
        let inspector = inspector(dir.path());
        let app_chat = crate::session::Session {
            id: "inspector-always-confirm-app".into(),
            ..Default::default()
        };
        let other_chat = crate::session::Session {
            id: "inspector-always-confirm-other".into(),
            ..Default::default()
        };
        set_session_always_confirm(&app_chat, &["developer__shell".to_string()]);

        for mode in [
            BioRouterMode::Auto,
            BioRouterMode::Approve,
            BioRouterMode::SmartApprove,
        ] {
            assert!(
                matches!(
                    action(&inspector, &app_chat, "developer__shell", mode).await,
                    InspectionAction::RequireApproval(Some(_))
                ),
                "a tool the app always confirms must ask in {mode:?}"
            );
        }
        assert_eq!(
            action(
                &inspector,
                &app_chat,
                "developer__text_editor",
                BioRouterMode::Auto
            )
            .await,
            InspectionAction::Allow,
            "a tool the app did not list still follows the mode"
        );
        assert_eq!(
            action(
                &inspector,
                &other_chat,
                "developer__shell",
                BioRouterMode::Auto
            )
            .await,
            InspectionAction::Allow,
            "another chat is not the app's"
        );

        // The person's own "always allow" does not lift the app's ask, and
        // their "never allow" still denies.
        inspector
            .permission_manager
            .update_user_permission("developer__shell", PermissionLevel::AlwaysAllow);
        assert!(matches!(
            action(
                &inspector,
                &app_chat,
                "developer__shell",
                BioRouterMode::Approve
            )
            .await,
            InspectionAction::RequireApproval(Some(_))
        ));
        inspector
            .permission_manager
            .update_user_permission("developer__shell", PermissionLevel::NeverAllow);
        assert_eq!(
            action(
                &inspector,
                &app_chat,
                "developer__shell",
                BioRouterMode::Approve
            )
            .await,
            InspectionAction::Deny
        );
        set_session_always_confirm(&app_chat, &[]);
    }
}
