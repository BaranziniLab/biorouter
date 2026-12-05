//! BR-18: per-action risk grading — the signal that makes `SmartApprove`
//! actually *smart* instead of a second name for `Approve`.
//!
//! Before this module, `PermissionInspector` carried two `HashSet<String>`s
//! (`readonly_tools` / `regular_tools`) that were constructed empty at
//! `agent.rs` with a "will be populated from extension manager" comment and had
//! no setter and no second construction site. The read-only short-circuit could
//! therefore never fire, the `read_only_hint` annotations every extension
//! carefully sets were ignored by the permission layer, and both gating modes
//! prompted on *every* call — including a plain file read.
//!
//! The replacement is a free, no-LLM signal: grade each tool from the MCP
//! `ToolAnnotations` the server already publishes, keep the grades in a
//! registry refreshed from the exact tool list handed to the model each turn,
//! and let the smart tier auto-approve only what grades `Low` (read-only).
//!
//! Grading is **fail-closed** in every ambiguous direction:
//! * a tool that claims *both* `read_only_hint: true` and
//!   `destructive_hint: true` is self-contradictory → [`ToolRisk::High`];
//! * a tool that says it writes but says nothing about destructiveness inherits
//!   MCP's own default for a non-read-only tool (destructive) → `High`;
//! * a tool with no annotations at all, or one the registry has never seen, is
//!   [`ToolRisk::Unknown`] → confirmed by default.
//!
//! Modelled on OpenHands' per-action `security_risk` + `ConfirmRisky(threshold,
//! confirm_unknown)` confirmation policy.

use std::collections::HashMap;
use std::sync::RwLock;

use biorouter_mcp::webdocuments::{DocumentAccess, DocumentTool};
use rmcp::model::{JsonObject, Tool, ToolAnnotations};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::config::Config;

/// Per-action risk grade for a tool call.
///
/// The `Ord` derive is load-bearing: `Low < Medium < High < Unknown`, so an
/// un-gradeable tool sorts above every graded one and a naive `>= threshold`
/// comparison already fails closed. [`SmartApproveConfig::requires_confirmation`]
/// still treats `Unknown` explicitly so it can be opted out of.
///
/// BR-63 also ships the grade to the confirmation card, so it is a wire type:
/// it serialises as `"low" | "medium" | "high" | "unknown"`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize, ToSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum ToolRisk {
    /// Read-only: retrieves information without mutating data or state.
    Low,
    /// Mutating but non-destructive (the tool says so itself).
    Medium,
    /// Destructive, or a writer that never disclaimed destructiveness.
    High,
    /// No usable annotation — the tool never told us. Fail closed.
    #[default]
    Unknown,
}

impl ToolRisk {
    /// Parse a configured threshold. Unrecognised values fall back to `Medium`
    /// (the safe default) rather than silently widening the auto-approve set.
    fn parse_threshold(raw: &str) -> ToolRisk {
        match raw.trim().to_ascii_lowercase().as_str() {
            "low" => ToolRisk::Low,
            "high" => ToolRisk::High,
            _ => ToolRisk::Medium,
        }
    }

    /// Short human-readable label used in approval reasons.
    pub fn label(self) -> &'static str {
        match self {
            ToolRisk::Low => "low",
            ToolRisk::Medium => "medium",
            ToolRisk::High => "high",
            ToolRisk::Unknown => "unknown",
        }
    }
}

/// Grade a tool from its MCP annotations.
///
/// See the module docs for why every ambiguous case grades upward.
pub fn grade_annotations(annotations: Option<&ToolAnnotations>) -> ToolRisk {
    let Some(a) = annotations else {
        return ToolRisk::Unknown;
    };

    // A destructive claim always wins, even over a (contradictory) read-only
    // claim — a mis-annotated "read-only" tool that also admits to destruction
    // must not slip into the auto-approve set.
    if a.destructive_hint == Some(true) {
        return ToolRisk::High;
    }

    if a.read_only_hint == Some(true) {
        return ToolRisk::Low;
    }

    match (a.read_only_hint, a.destructive_hint) {
        // Explicitly a non-destructive writer.
        (_, Some(false)) => ToolRisk::Medium,
        // Says it writes, says nothing about destructiveness. MCP's own default
        // for a non-read-only tool is `destructive: true` — honour it.
        (Some(false), None) => ToolRisk::High,
        // Annotations present but neither hint set (e.g. only a title).
        _ => ToolRisk::Unknown,
    }
}

/// Grade a whole [`Tool`].
pub fn grade_tool(tool: &Tool) -> ToolRisk {
    grade_annotations(tool.annotations.as_ref())
}

/// The smart tier's confirmation policy (OpenHands `ConfirmRisky`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmartApproveConfig {
    /// Master switch for the whole BR-18 risk tier. `false` restores the old
    /// behaviour (SmartApprove == Approve: confirm everything).
    /// `SMART_APPROVE_RISK_GRADING`, default `true`.
    pub enabled: bool,
    /// Lowest grade that still requires a human. Grades `>= threshold` confirm.
    /// `SMART_APPROVE_RISK_THRESHOLD` = `low` | `medium` | `high`, default
    /// `medium` — i.e. only read-only (`Low`) calls auto-approve.
    pub threshold: ToolRisk,
    /// Whether an un-gradeable tool must be confirmed.
    /// `SMART_APPROVE_CONFIRM_UNKNOWN`, default `true` (fail closed).
    pub confirm_unknown: bool,
    /// Consult the LLM permission judge for tools the annotations cannot grade,
    /// applying its verdict only to the inspected invocation.
    /// `SMART_APPROVE_JUDGE`, default `false` — it costs a provider round-trip
    /// on the critical path, so it is opt-in.
    pub judge_unknown: bool,
}

impl Default for SmartApproveConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold: ToolRisk::Medium,
            confirm_unknown: true,
            judge_unknown: false,
        }
    }
}

impl SmartApproveConfig {
    /// Read the policy from config/env, falling back to the safe defaults.
    pub fn from_config() -> Self {
        let config = Config::global();
        let defaults = Self::default();
        Self {
            enabled: config
                .get_param::<bool>("SMART_APPROVE_RISK_GRADING")
                .unwrap_or(defaults.enabled),
            threshold: config
                .get_param::<String>("SMART_APPROVE_RISK_THRESHOLD")
                .map(|raw| ToolRisk::parse_threshold(&raw))
                .unwrap_or(defaults.threshold),
            confirm_unknown: config
                .get_param::<bool>("SMART_APPROVE_CONFIRM_UNKNOWN")
                .unwrap_or(defaults.confirm_unknown),
            judge_unknown: config
                .get_param::<bool>("SMART_APPROVE_JUDGE")
                .unwrap_or(defaults.judge_unknown),
        }
    }

    /// Whether a call of this grade needs a human.
    pub fn requires_confirmation(&self, risk: ToolRisk) -> bool {
        match risk {
            ToolRisk::Unknown => self.confirm_unknown,
            graded => graded >= self.threshold,
        }
    }
}

/// Tool-name → risk grade, refreshed from the exact tool list handed to the
/// model each turn (`prepare_tools_and_prompt`), so platform/frontend tools and
/// freshly-enabled extensions are graded too — not just whatever the extension
/// manager happened to expose at agent construction.
///
/// A tool the registry has never seen grades [`ToolRisk::Unknown`], so a tool
/// call arriving before any refresh (or naming a tool that no longer exists)
/// fails closed.
#[derive(Debug, Default)]
pub struct ToolRiskRegistry {
    risks: RwLock<HashMap<String, ToolRisk>>,
}

impl ToolRiskRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace the table with grades derived from `tools`.
    pub fn refresh_from_tools(&self, tools: &[Tool]) {
        let graded: HashMap<String, ToolRisk> = tools
            .iter()
            .map(|tool| (tool.name.to_string(), grade_tool(tool)))
            .collect();
        if let Ok(mut risks) = self.risks.write() {
            *risks = graded;
        }
    }

    /// The grade for `tool_name`; [`ToolRisk::Unknown`] when unseen.
    pub fn risk_for(&self, tool_name: &str) -> ToolRisk {
        self.risks
            .read()
            .ok()
            .and_then(|risks| risks.get(tool_name).copied())
            .unwrap_or(ToolRisk::Unknown)
    }

    /// The grade for one call. For the three Web & Documents tools the grade
    /// depends on the operation (J-P02):
    ///
    /// * a read keeps the tool's own grade. It is never lowered by name,
    ///   because this sees only a name and a configured extension can reuse
    ///   the `webdocuments` key; the bundled tools publish no annotation, so
    ///   their reads grade [`ToolRisk::Unknown`]. A read's safety comes from
    ///   folder admission at dispatch, not from this grade.
    /// * every other operation is a write and grades [`ToolRisk::High`]: the
    ///   known writes, and an operation this build does not know, a missing
    ///   one or one of the wrong type. `Unknown` would let a person who opted
    ///   out of confirming ungraded tools skip it.
    pub fn risk_for_call(&self, tool_name: &str, arguments: Option<&JsonObject>) -> ToolRisk {
        let Some(tool) = DocumentTool::from_prefixed_name(tool_name) else {
            return self.risk_for(tool_name);
        };
        match tool.access(arguments) {
            Some(DocumentAccess::Read) => self.risk_for(tool_name),
            Some(DocumentAccess::Write) | None => ToolRisk::High,
        }
    }

    /// Test/diagnostic helper: number of graded tools.
    pub fn len(&self) -> usize {
        self.risks.read().map(|r| r.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::object;
    use std::sync::Arc;

    fn tool(name: &str, annotations: Option<ToolAnnotations>) -> Tool {
        let t = Tool::new(
            name.to_string(),
            "desc".to_string(),
            Arc::new(object!({"type": "object", "properties": {}})),
        );
        match annotations {
            Some(a) => t.annotate(a),
            None => t,
        }
    }

    fn annot(read_only: Option<bool>, destructive: Option<bool>) -> ToolAnnotations {
        ToolAnnotations {
            title: None,
            read_only_hint: read_only,
            destructive_hint: destructive,
            idempotent_hint: None,
            open_world_hint: None,
        }
    }

    #[test]
    fn read_only_annotation_grades_low() {
        assert_eq!(
            grade_annotations(Some(&annot(Some(true), Some(false)))),
            ToolRisk::Low
        );
        // read-only with destructiveness unstated is still read-only
        assert_eq!(
            grade_annotations(Some(&annot(Some(true), None))),
            ToolRisk::Low
        );
    }

    #[test]
    fn destructive_annotation_grades_high_even_when_also_read_only() {
        // Self-contradictory annotation: fail closed on the destructive claim.
        assert_eq!(
            grade_annotations(Some(&annot(Some(true), Some(true)))),
            ToolRisk::High
        );
        assert_eq!(
            grade_annotations(Some(&annot(Some(false), Some(true)))),
            ToolRisk::High
        );
    }

    #[test]
    fn non_destructive_writer_grades_medium() {
        assert_eq!(
            grade_annotations(Some(&annot(Some(false), Some(false)))),
            ToolRisk::Medium
        );
    }

    #[test]
    fn writer_without_destructive_hint_grades_high() {
        // MCP's default for a non-read-only tool is destructive: true.
        assert_eq!(
            grade_annotations(Some(&annot(Some(false), None))),
            ToolRisk::High
        );
    }

    #[test]
    fn missing_or_empty_annotations_grade_unknown() {
        assert_eq!(grade_annotations(None), ToolRisk::Unknown);
        assert_eq!(
            grade_annotations(Some(&annot(None, None))),
            ToolRisk::Unknown
        );
    }

    #[test]
    fn registry_grades_from_the_tool_list_and_fails_closed_on_unseen() {
        let registry = ToolRiskRegistry::new();
        registry.refresh_from_tools(&[
            tool("dev__read_file", Some(annot(Some(true), Some(false)))),
            tool("dev__shell", Some(annot(Some(false), Some(true)))),
            tool("mystery__thing", None),
        ]);

        assert_eq!(registry.risk_for("dev__read_file"), ToolRisk::Low);
        assert_eq!(registry.risk_for("dev__shell"), ToolRisk::High);
        assert_eq!(registry.risk_for("mystery__thing"), ToolRisk::Unknown);
        // never seen at all
        assert_eq!(registry.risk_for("dev__nope"), ToolRisk::Unknown);
        assert_eq!(registry.len(), 3);
    }

    #[test]
    fn refresh_replaces_rather_than_merges() {
        let registry = ToolRiskRegistry::new();
        registry.refresh_from_tools(&[tool("a__x", Some(annot(Some(true), Some(false))))]);
        assert_eq!(registry.risk_for("a__x"), ToolRisk::Low);

        // Extension disabled; its tools must stop being auto-approvable.
        registry.refresh_from_tools(&[tool("b__y", Some(annot(Some(true), Some(false))))]);
        assert_eq!(registry.risk_for("a__x"), ToolRisk::Unknown);
        assert_eq!(registry.risk_for("b__y"), ToolRisk::Low);
    }

    #[test]
    fn default_policy_auto_approves_only_read_only() {
        let cfg = SmartApproveConfig::default();
        assert!(!cfg.requires_confirmation(ToolRisk::Low));
        assert!(cfg.requires_confirmation(ToolRisk::Medium));
        assert!(cfg.requires_confirmation(ToolRisk::High));
        assert!(cfg.requires_confirmation(ToolRisk::Unknown));
    }

    #[test]
    fn threshold_high_also_auto_approves_medium() {
        let cfg = SmartApproveConfig {
            threshold: ToolRisk::High,
            ..SmartApproveConfig::default()
        };
        assert!(!cfg.requires_confirmation(ToolRisk::Low));
        assert!(!cfg.requires_confirmation(ToolRisk::Medium));
        assert!(cfg.requires_confirmation(ToolRisk::High));
        // Unknown is governed by confirm_unknown, not the threshold.
        assert!(cfg.requires_confirmation(ToolRisk::Unknown));
    }

    #[test]
    fn threshold_low_confirms_everything() {
        let cfg = SmartApproveConfig {
            threshold: ToolRisk::Low,
            ..SmartApproveConfig::default()
        };
        assert!(cfg.requires_confirmation(ToolRisk::Low));
        assert!(cfg.requires_confirmation(ToolRisk::Medium));
    }

    #[test]
    fn confirm_unknown_can_be_opted_out() {
        let cfg = SmartApproveConfig {
            confirm_unknown: false,
            ..SmartApproveConfig::default()
        };
        assert!(!cfg.requires_confirmation(ToolRisk::Unknown));
        assert!(cfg.requires_confirmation(ToolRisk::High));
    }

    #[test]
    fn unparseable_threshold_falls_back_to_medium() {
        assert_eq!(ToolRisk::parse_threshold("banana"), ToolRisk::Medium);
        assert_eq!(ToolRisk::parse_threshold(""), ToolRisk::Medium);
        assert_eq!(ToolRisk::parse_threshold("  HIGH "), ToolRisk::High);
        assert_eq!(ToolRisk::parse_threshold("Low"), ToolRisk::Low);
    }

    const DOCUMENT_TOOLS: [&str; 3] = [
        "webdocuments__docx_tool",
        "webdocuments__pdf_tool",
        "webdocuments__xlsx_tool",
    ];

    /// J-P02: a document read keeps its tool's own grade, and every other
    /// document operation grades as a write, even where the tool claims to be
    /// read-only. Ten operations, all of the three tools' read and write
    /// operations, plus ones this build does not know.
    #[test]
    fn document_reads_keep_their_grade_and_every_other_operation_is_a_write() {
        let registry = ToolRiskRegistry::new();
        let claims_read_only: Vec<Tool> = DOCUMENT_TOOLS
            .iter()
            .map(|name| tool(name, Some(annot(Some(true), Some(false)))))
            .collect();
        registry.refresh_from_tools(&claims_read_only);
        for (name, operation, access) in [
            (
                "webdocuments__docx_tool",
                "extract_text",
                Some(DocumentAccess::Read),
            ),
            (
                "webdocuments__docx_tool",
                "update_doc",
                Some(DocumentAccess::Write),
            ),
            ("webdocuments__docx_tool", "render", None),
            (
                "webdocuments__pdf_tool",
                "extract_text",
                Some(DocumentAccess::Read),
            ),
            (
                "webdocuments__pdf_tool",
                "extract_images",
                Some(DocumentAccess::Write),
            ),
            ("webdocuments__pdf_tool", "EXTRACT_TEXT", None),
            (
                "webdocuments__xlsx_tool",
                "list_worksheets",
                Some(DocumentAccess::Read),
            ),
            (
                "webdocuments__xlsx_tool",
                "get_columns",
                Some(DocumentAccess::Read),
            ),
            (
                "webdocuments__xlsx_tool",
                "get_range",
                Some(DocumentAccess::Read),
            ),
            (
                "webdocuments__xlsx_tool",
                "find_text",
                Some(DocumentAccess::Read),
            ),
            (
                "webdocuments__xlsx_tool",
                "get_cell",
                Some(DocumentAccess::Read),
            ),
            (
                "webdocuments__xlsx_tool",
                "update_cell",
                Some(DocumentAccess::Write),
            ),
            (
                "webdocuments__xlsx_tool",
                "save",
                Some(DocumentAccess::Write),
            ),
            ("webdocuments__xlsx_tool", "delete_sheet", None),
        ] {
            let arguments = object!({"path": "fixture", "operation": operation});
            let document = DocumentTool::from_prefixed_name(name).unwrap();
            assert_eq!(
                document.access(Some(&arguments)),
                access,
                "{name} {operation}"
            );
            let expected = if access == Some(DocumentAccess::Read) {
                ToolRisk::Low
            } else {
                ToolRisk::High
            };
            assert_eq!(
                registry.risk_for_call(name, Some(&arguments)),
                expected,
                "{name} {operation}"
            );
        }
        for name in DOCUMENT_TOOLS {
            assert_eq!(registry.risk_for_call(name, None), ToolRisk::High, "{name}");
            for arguments in [object!({"path": "fixture"}), object!({"operation": 7})] {
                assert_eq!(
                    registry.risk_for_call(name, Some(&arguments)),
                    ToolRisk::High,
                    "{name} {arguments:?}"
                );
            }
        }
    }

    /// The grade is never lowered by name: `risk_for_call` sees only a tool
    /// name, and a configured extension can reuse the `webdocuments` key. The
    /// bundled tools publish no annotation, so their reads stay `Unknown` and
    /// a read from a tool that says it is destructive stays `High`. An unknown
    /// operation is `High`, never `Unknown`, so a person who opted out of
    /// confirming ungraded tools still confirms it.
    #[test]
    fn a_document_operation_is_never_graded_lower_than_its_tool_and_unknown_is_a_write() {
        let registry = ToolRiskRegistry::new();
        registry.refresh_from_tools(&[
            tool("webdocuments__pdf_tool", None),
            tool(
                "webdocuments__docx_tool",
                Some(annot(Some(false), Some(true))),
            ),
        ]);
        let read = object!({"path": "fixture", "operation": "extract_text"});
        assert_eq!(
            registry.risk_for_call("webdocuments__pdf_tool", Some(&read)),
            ToolRisk::Unknown
        );
        assert_eq!(
            registry.risk_for_call("webdocuments__docx_tool", Some(&read)),
            ToolRisk::High
        );
        // A tool the registry never saw reads as unseen, not as a read.
        assert_eq!(
            registry.risk_for_call(
                "webdocuments__xlsx_tool",
                Some(&object!({"operation": "get_cell"}))
            ),
            ToolRisk::Unknown
        );

        let opted_out = SmartApproveConfig {
            confirm_unknown: false,
            ..SmartApproveConfig::default()
        };
        let unknown = object!({"path": "fixture", "operation": "render"});
        assert!(opted_out.requires_confirmation(
            registry.risk_for_call("webdocuments__pdf_tool", Some(&unknown))
        ));
        assert!(
            opted_out.requires_confirmation(registry.risk_for_call("webdocuments__pdf_tool", None))
        );
    }

    /// Judge one call the way a Code Execution script's call is judged, with
    /// nobody to ask.
    async fn judged_by_the_script_gate(
        gate: &crate::agents::script_call_gate::ScriptCallGate,
        name: &str,
        arguments: JsonObject,
    ) -> crate::agents::script_call_gate::ScriptCallVerdict {
        let call = rmcp::model::CallToolRequestParams {
            task: None,
            meta: None,
            name: name.to_string().into(),
            arguments: Some(arguments),
        };
        let risks = ToolRiskRegistry::new();
        let stop = tokio_util::sync::CancellationToken::new();
        crate::user_surface::without_human_surface(gate.judge(
            call,
            crate::privacy::CallCapability::for_test_restricted(),
            &risks,
            &stop,
        ))
        .await
    }

    /// J-P02: a Code Execution script's document call faces the script gate
    /// the way a direct call faces the agent loop, in every mode that runs
    /// tools and with the three tools set to always allow. A read runs, every
    /// write is put to a person (refused at once here, where nobody can be
    /// asked, never run), and an operation the gate does not know, a missing
    /// one or one of the wrong type is refused outright.
    #[tokio::test]
    async fn a_scripts_document_write_is_put_to_a_person_and_an_unknown_operation_refused() {
        use crate::agents::script_call_gate::{test_support::gate, ScriptCallVerdict};
        use crate::config::permission::PermissionLevel;
        use crate::config::BioRouterMode;

        for mode in [
            BioRouterMode::Auto,
            BioRouterMode::Approve,
            BioRouterMode::SmartApprove,
        ] {
            let dir = tempfile::TempDir::new().unwrap();
            let hooks = Arc::new(crate::hooks::HooksManager::with_config(
                crate::hooks::HooksConfig::default(),
                false,
                Arc::new(tokio::sync::Mutex::new(None)),
            ));
            let (gate, permissions) = gate(dir.path(), mode, hooks, false).await;
            for name in DOCUMENT_TOOLS {
                permissions.update_user_permission(name, PermissionLevel::AlwaysAllow);
            }

            let read = judged_by_the_script_gate(
                &gate,
                "webdocuments__pdf_tool",
                object!({"path": "report.pdf", "operation": "extract_text"}),
            )
            .await;
            assert!(
                matches!(read, ScriptCallVerdict::Run(_)),
                "{mode:?}: {read:?}"
            );

            for (name, operation) in [
                ("webdocuments__docx_tool", "update_doc"),
                ("webdocuments__pdf_tool", "extract_images"),
                ("webdocuments__xlsx_tool", "update_cell"),
                ("webdocuments__xlsx_tool", "save"),
            ] {
                let verdict = judged_by_the_script_gate(
                    &gate,
                    name,
                    object!({"path": "report", "operation": operation}),
                )
                .await;
                let ScriptCallVerdict::Refuse(refusal) = verdict else {
                    panic!("{mode:?}: a script's {name} {operation} ran unasked: {verdict:?}");
                };
                assert_eq!(
                    refusal.kind, "approval_unavailable",
                    "{mode:?}: {name} {operation} was not put to a person: {refusal:?}"
                );
            }

            for arguments in [
                object!({"path": "report.pdf", "operation": "render"}),
                object!({"path": "report.pdf"}),
                object!({"path": "report.pdf", "operation": 7}),
            ] {
                let verdict =
                    judged_by_the_script_gate(&gate, "webdocuments__pdf_tool", arguments.clone())
                        .await;
                let ScriptCallVerdict::Refuse(refusal) = verdict else {
                    panic!("{mode:?}: {arguments:?} ran: {verdict:?}");
                };
                assert_eq!(
                    refusal.kind, "permission_denied",
                    "{mode:?}: {arguments:?}: {refusal:?}"
                );
            }
        }
    }

    #[test]
    fn unknown_sorts_above_every_graded_risk() {
        assert!(ToolRisk::Low < ToolRisk::Medium);
        assert!(ToolRisk::Medium < ToolRisk::High);
        assert!(ToolRisk::High < ToolRisk::Unknown);
        assert_eq!(ToolRisk::default(), ToolRisk::Unknown);
    }
}
