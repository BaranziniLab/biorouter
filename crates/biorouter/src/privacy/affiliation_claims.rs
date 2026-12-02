//! Matches verified account claims to administrator-configured restrictions.

use serde::{de, Deserialize, Deserializer};

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AccountClaimKind {
    EntraTenant,
    WorkspaceDomain,
    BoxEnterprise,
    AwsOrganization,
    ImapHostSuffix,
}

/// Evidence tied to the verifier for the current account and operation.
pub struct ValidatedAccountClaim<'a> {
    kind: AccountClaimKind,
    issuer: &'a str,
    value: &'a str,
}

impl<'a> ValidatedAccountClaim<'a> {
    /// The caller must verify the claim from the authenticated account response.
    /// The issuer comes from that verifier's trusted provenance.
    #[allow(
        dead_code,
        reason = "the authenticated account adapters are wired separately"
    )]
    pub(crate) fn from_verified_source(
        kind: AccountClaimKind,
        issuer: &'a str,
        value: &'a str,
    ) -> Self {
        Self {
            kind,
            issuer,
            value,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    kind: AccountClaimKind,
    issuer: String,
    value: String,
    institution: String,
}

impl Rule {
    fn validate(&self) -> Result<(), &'static str> {
        if !valid_identifier(&self.issuer) {
            return Err("issuer");
        }
        let valid_value = match self.kind {
            AccountClaimKind::WorkspaceDomain | AccountClaimKind::ImapHostSuffix => {
                valid_dns_name(&self.value)
            }
            _ => valid_identifier(&self.value),
        };
        if !valid_value {
            return Err("value");
        }
        if self.institution.is_empty()
            || self.institution.len() > 63
            || !self
                .institution
                .starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            || !self
                .institution
                .ends_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            || !self
                .institution
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err("institution");
        }
        Ok(())
    }

    fn matches(&self, claim: &ValidatedAccountClaim<'_>) -> bool {
        if self.kind != claim.kind || self.issuer != claim.issuer {
            return false;
        }
        match self.kind {
            AccountClaimKind::WorkspaceDomain => self.value.eq_ignore_ascii_case(claim.value),
            AccountClaimKind::ImapHostSuffix => {
                let host = claim.value.strip_suffix('.').unwrap_or(claim.value);
                valid_dns_name(host) && matches_dns_suffix(host, &self.value)
            }
            _ => self.value == claim.value,
        }
    }
}

/// Deserialized from an administrator-controlled list of claim mappings.
#[derive(Default)]
pub struct AccountAffiliationRules(Vec<Rule>);

impl AccountAffiliationRules {
    /// Adds each matching institution's restriction to the existing decision.
    /// The callback must independently evaluate data flow for that institution.
    pub fn permits(
        &self,
        baseline_permits: bool,
        claim: &ValidatedAccountClaim<'_>,
        institution_permits: impl FnMut(&str) -> bool,
    ) -> bool {
        baseline_permits
            && self
                .0
                .iter()
                .filter(|rule| rule.matches(claim))
                .map(|rule| rule.institution.as_str())
                .all(institution_permits)
    }
}

impl<'de> Deserialize<'de> for AccountAffiliationRules {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let rows = Vec::<Rule>::deserialize(deserializer)?;
        for (index, rule) in rows.iter().enumerate() {
            if let Err(field) = rule.validate() {
                return Err(de::Error::custom(format_args!(
                    "invalid {field} in account affiliation row {}",
                    index + 1
                )));
            }
        }
        Ok(Self(rows))
    }
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty() && value.len() <= 1024 && value.bytes().all(|byte| byte.is_ascii_graphic())
}

fn valid_dns_name(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

fn matches_dns_suffix(host: &str, suffix: &str) -> bool {
    let Some(offset) = host.len().checked_sub(suffix.len()) else {
        return false;
    };
    (offset == 0 || host.as_bytes()[offset - 1] == b'.')
        && host[offset..].eq_ignore_ascii_case(suffix)
}
