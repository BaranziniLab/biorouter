use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub enum Permission {
    AlwaysAllow,
    AllowOnce,
    Cancel,
    DenyOnce,
    AlwaysDeny,
    /// The surface refused, and no person said no to this call: the wait ran out, the
    /// page was gone, there was no terminal to ask at, or the surface cannot take the
    /// answer.
    DenyUnanswered,
}

impl Permission {
    /// Did a person look at the card and refuse the call?
    pub fn is_a_persons_no(&self) -> bool {
        matches!(self, Self::DenyOnce | Self::AlwaysDeny)
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, ToSchema)]
pub enum PrincipalType {
    Extension,
    Tool,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct PermissionConfirmation {
    pub principal_type: PrincipalType,
    pub permission: Permission,
}
