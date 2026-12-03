use super::account_claims::{AccountAffiliationRules, AccountClaimKind, ValidatedAccountClaim};

const ISSUER: &str = "https://issuer.example.test";
const OTHER_ISSUER: &str = "https://other.example.test";

fn row(kind: &str, value: &str, institution: &str) -> serde_json::Value {
    serde_json::json!({
        "kind": kind,
        "issuer": ISSUER,
        "value": value,
        "institution": institution
    })
}

fn rules(rows: Vec<serde_json::Value>) -> AccountAffiliationRules {
    serde_json::from_value(serde_json::Value::Array(rows)).unwrap()
}

#[test]
fn all_claim_kinds_can_restrict_but_cannot_allow() {
    use AccountClaimKind::*;
    for (kind, key, pattern, value) in [
        (EntraTenant, "entra_tenant", "tenant-a", "tenant-a"),
        (
            WorkspaceDomain,
            "workspace_domain",
            "lab.example.test",
            "lab.example.test",
        ),
        (BoxEnterprise, "box_enterprise", "box-a", "box-a"),
        (
            AwsOrganization,
            "aws_organization",
            "o-example",
            "o-example",
        ),
        (
            ImapHostSuffix,
            "imap_host_suffix",
            "mail.example.test",
            "inbox.MAIL.example.test",
        ),
    ] {
        let rules = rules(vec![row(key, pattern, "invented-lab")]);
        let claim = ValidatedAccountClaim::from_verified_source(kind, ISSUER, value);
        assert!(!rules.permits(true, &claim, |_| false));
        assert!(!rules.permits(false, &claim, |_| true));
        assert!(rules.permits(true, &claim, |institution| institution == "invented-lab"));
    }
}

#[test]
fn matches_are_issuer_and_kind_scoped_and_empty_rules_preserve_the_baseline() {
    use AccountClaimKind::*;
    let tenant = ValidatedAccountClaim::from_verified_source(EntraTenant, ISSUER, "tenant-a");
    let other_issuer =
        ValidatedAccountClaim::from_verified_source(EntraTenant, OTHER_ISSUER, "tenant-a");
    let other_kind = ValidatedAccountClaim::from_verified_source(BoxEnterprise, ISSUER, "tenant-a");
    let rules = rules(vec![row("entra_tenant", "tenant-a", "invented-lab")]);
    assert!(rules.permits(true, &other_issuer, |_| false));
    assert!(rules.permits(true, &other_kind, |_| false));
    assert!(!rules.permits(false, &other_issuer, |_| true));
    assert!(AccountAffiliationRules::default().permits(true, &tenant, |_| false));
    assert!(!AccountAffiliationRules::default().permits(false, &tenant, |_| true));
}

#[test]
fn imap_suffix_requires_a_dns_label_boundary_and_all_matching_rules() {
    let rules = rules(vec![
        row("imap_host_suffix", "mail.example.test", "invented-lab"),
        row("imap_host_suffix", "example.test", "invented-university"),
    ]);
    let claim = |host| {
        ValidatedAccountClaim::from_verified_source(AccountClaimKind::ImapHostSuffix, ISSUER, host)
    };
    assert!(
        !rules.permits(true, &claim("inbox.mail.example.test"), |institution| {
            institution == "invented-university"
        })
    );
    assert!(
        rules.permits(true, &claim("inbox.notmail.example.test"), |institution| {
            institution == "invented-university"
        })
    );
    assert!(!rules.permits(true, &claim("mail.example.test"), |_| false));
}

#[test]
fn rejects_malformed_rules_as_a_whole() {
    let mut unknown_field = row("entra_tenant", "tenant-a", "invented-lab");
    unknown_field["issur"] = serde_json::json!(ISSUER);
    let mut missing_issuer = row("entra_tenant", "tenant-a", "invented-lab");
    missing_issuer.as_object_mut().unwrap().remove("issuer");
    for malformed in [
        unknown_field,
        missing_issuer,
        row("unknown_claim_kind", "tenant-a", "invented-lab"),
        row("entra_tenant", "", "invented-lab"),
        row("entra_tenant", "tenant-a", "Invented Lab"),
        row("workspace_domain", "*.example.test", "invented-lab"),
        row("imap_host_suffix", "https://example.test", "invented-lab"),
    ] {
        assert!(
            serde_json::from_value::<AccountAffiliationRules>(serde_json::json!([
                row("entra_tenant", "tenant-b", "invented-lab"),
                malformed
            ]))
            .is_err()
        );
    }
}
