pub mod activity;
pub(crate) mod chat_fts;
pub mod chat_history_search;
mod diagnostics;
pub mod extension_data;
mod legacy;
pub mod message_blobs;
pub mod session_manager;
#[cfg(windows)]
mod storage_permissions;

pub use chat_history_search::SearchReach;
/// For `providers::utils`'s test that a request log lands where a bundle reads.
#[cfg(test)]
pub(crate) use diagnostics::DiagnosticsSources;
pub use diagnostics::{generate_diagnostics, get_system_info, DiagnosticsScope, SystemInfo};
pub use extension_data::{
    EnabledExtensionsState, ExtensionData, ExtensionState, TodoItem, TodoState, TodoStatus,
};
pub use session_manager::deferred_writes::{DeferredWritesGuard, DeferredWritesStatus};
pub use session_manager::{
    AcpOrigin, ActivityWindow, ChatOrigin, DailyActivity, DecisionUsageSubtotal, ModelUsageRow,
    RequestUsage, Session, SessionInsights, SessionManager, SessionOrigin, SessionSummary,
    SessionType, SessionUpdateBuilder, SideUsageEntry, SpendSnapshot, UsageChatKind, UsageGroup,
    UsageReportChat, UsageReportRow, UsageSummary, UsageTotals, WorkingDirUpdate,
    DEFAULT_SESSION_NAME,
};
