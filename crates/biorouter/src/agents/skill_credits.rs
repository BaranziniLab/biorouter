//! A skill's own credit, as its SKILL.md front matter states it.
//!
//! Format 2 of the biorouter-skills catalog writes three keys into every
//! SKILL.md's `metadata` map, generated from the catalog row
//! (`scripts/lib/frontmatter.mjs` and `catalog-rules.mjs` there):
//!
//! ```yaml
//! metadata:
//!   origin: "adapted"
//!   credit: "Adapted from medsci-skills by Aperivue (MIT)."
//!   curated_by: "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF."
//! ```
//!
//! Biorouter's own built-in skills carry the same three keys. The catalog
//! (`skill_catalog`) reports them so the interface can show where an installed
//! skill came from in the same words the BAAM page uses.
//!
//! Read from a separate YAML pass, exactly as `metadata.status` is
//! (`skill_redirects::stub_status_in_frontmatter`), so a `metadata` block of
//! any other shape can never make a skill unparseable: a value that is missing,
//! not a string, more than one line, longer than
//! [`MAX_CREDIT_TEXT_BYTES`](crate::marketplace_credits::MAX_CREDIT_TEXT_BYTES)
//! or carrying a control or bidirectional formatting character is dropped and
//! the skill loads as before. An `origin` outside the four is read as unknown.
//!
//! These are the skill's statements about itself, like its description: shown
//! as text, and trusted for one thing only. Together with `metadata.version`
//! they make up the BAAM marker ([`skill_marker_in_frontmatter`]), which
//! decides whether BAAM's own verified release may replace a folder that
//! already has a BAAM id's name in Biorouter's skills root
//! (`skill_package::update`'s adoption). That replacement always keeps the
//! folder as a backup in the person's-copy pool, and a marked copy that states
//! the published version but differs is asked about, never replaced.

use serde::{Deserialize, Serialize};

use crate::marketplace_credits::{clean_credit_text, CreditOrigin};

/// The three provenance keys of a SKILL.md, each optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillCredit {
    pub origin: Option<CreditOrigin>,
    /// The generated credit line ("Made by the Baranzini Lab (Wanjun Gu, UCSF).").
    pub credit: Option<String>,
    /// The curator line, when the file states one.
    pub curated_by: Option<String>,
}

impl SkillCredit {
    pub fn is_empty(&self) -> bool {
        self.origin.is_none() && self.credit.is_none() && self.curated_by.is_none()
    }
}

/// The credit a front matter block (the text between the `---` lines) states,
/// or `None` when it states none this reader can use.
pub(crate) fn skill_credit_in_frontmatter(yaml: &str) -> Option<SkillCredit> {
    let value: serde_yaml::Value = serde_yaml::from_str(yaml).ok()?;
    let metadata = value.get("metadata")?;
    let text = |key: &str| {
        metadata
            .get(key)
            .and_then(serde_yaml::Value::as_str)
            .and_then(clean_credit_text)
    };
    let credit = SkillCredit {
        origin: metadata
            .get("origin")
            .and_then(serde_yaml::Value::as_str)
            .and_then(CreditOrigin::parse),
        credit: text("credit"),
        curated_by: text("curated_by"),
    };
    (!credit.is_empty()).then_some(credit)
}

/// The curator line every BAAM release writes, exactly.
pub(crate) const BAAM_CURATOR_LINE: &str =
    "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.";

/// The lines a BAAM release writes into every SKILL.md: a plain
/// `metadata.version`, an `origin` of the four, and the curator line when one
/// is present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SkillMarker {
    pub version: semver::Version,
    pub origin: CreditOrigin,
}

/// The plain `metadata.version` a front matter block states, or `None`.
pub(crate) fn skill_version_in_frontmatter(yaml: &str) -> Option<String> {
    let value: serde_yaml::Value = serde_yaml::from_str(yaml).ok()?;
    let version = value.get("metadata")?.get("version")?.as_str()?;
    crate::marketplace_declarations::is_plain_version(version).then(|| version.to_owned())
}

/// The BAAM marker a front matter block carries, or `None` when any part of
/// it is missing or different: `metadata.version` a plain version,
/// `metadata.origin` one of the four, and `metadata.curated_by`, when present,
/// exactly [`BAAM_CURATOR_LINE`].
pub(crate) fn skill_marker_in_frontmatter(yaml: &str) -> Option<SkillMarker> {
    let value: serde_yaml::Value = serde_yaml::from_str(yaml).ok()?;
    let metadata = value.get("metadata")?;
    let version = metadata.get("version")?.as_str()?;
    if !crate::marketplace_declarations::is_plain_version(version) {
        return None;
    }
    let origin = CreditOrigin::parse(metadata.get("origin")?.as_str()?)?;
    if let Some(curated) = metadata.get("curated_by") {
        if curated.as_str() != Some(BAAM_CURATOR_LINE) {
            return None;
        }
    }
    Some(SkillMarker {
        version: semver::Version::parse(version).ok()?,
        origin,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marker_needs_a_plain_version_a_known_origin_and_the_exact_curator_line() {
        let ok = "name: x\ndescription: y\nmetadata:\n  version: \"1.2.0\"\n  origin: \"in-house\"\n  curated_by: \"Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.\"\n";
        let marker = skill_marker_in_frontmatter(ok).unwrap();
        assert_eq!(marker.version, semver::Version::new(1, 2, 0));
        assert_eq!(marker.origin, CreditOrigin::InHouse);
        assert_eq!(skill_version_in_frontmatter(ok).as_deref(), Some("1.2.0"));
        let no_curator =
            "name: x\ndescription: y\nmetadata:\n  version: \"1.0.0\"\n  origin: adapted\n";
        assert!(skill_marker_in_frontmatter(no_curator).is_some());
        for bad in [
            "name: x\ndescription: y\nmetadata:\n  version: \"1.0.0\"\n",
            "name: x\ndescription: y\nmetadata:\n  version: \"1.0\"\n  origin: adapted\n",
            "name: x\ndescription: y\nmetadata:\n  version: \"1.0.0\"\n  origin: native\n",
            "name: x\ndescription: y\nmetadata:\n  version: \"1.0.0\"\n  origin: adapted\n  curated_by: \"Curated by someone else.\"\n",
            "name: x\ndescription: y\n",
        ] {
            assert_eq!(skill_marker_in_frontmatter(bad), None, "{bad}");
        }
    }

    const CURATED: &str = "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.";

    #[test]
    fn the_three_keys_are_read_as_format_2_writes_them() {
        let yaml = r#"name: code-simplifier
description: Simplify code.
license: Apache-2.0
metadata:
  version: "1.1.1"
  origin: "adapted"
  upstream: "anthropics/claude-plugins-official/plugins/code-simplifier@de573bd84695c6657b28f05ffe32c37bb54d1f55"
  credit: "Adapted from code-simplifier plugin by Anthropic (Apache-2.0)."
  curated_by: "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF."
"#;
        assert_eq!(
            skill_credit_in_frontmatter(yaml),
            Some(SkillCredit {
                origin: Some(CreditOrigin::Adapted),
                credit: Some(
                    "Adapted from code-simplifier plugin by Anthropic (Apache-2.0).".to_owned()
                ),
                curated_by: Some(CURATED.to_owned()),
            })
        );
    }

    #[test]
    fn escaped_quotes_and_backslashes_are_read_as_yaml_reads_them() {
        let yaml = r#"name: x
description: y
metadata:
  credit: "From \"bio\" \\ Skills by GPTomics (MIT)."
"#;
        assert_eq!(
            skill_credit_in_frontmatter(yaml).unwrap().credit.as_deref(),
            Some(r#"From "bio" \ Skills by GPTomics (MIT)."#)
        );
    }

    #[test]
    fn a_format_1_origin_is_unknown_and_states_nothing_else() {
        let yaml =
            "name: x\ndescription: y\nmetadata:\n  version: \"1.0.0\"\n  origin: \"native\"\n";
        assert_eq!(skill_credit_in_frontmatter(yaml), None);
        let lab = "name: x\ndescription: y\nmetadata:\n  origin: lab\n  credit: \"Made by the Baranzini Lab (Wanjun Gu, UCSF).\"\n";
        let credit = skill_credit_in_frontmatter(lab).unwrap();
        assert_eq!(credit.origin, None);
        assert!(credit.credit.is_some());
    }

    #[test]
    fn values_that_are_not_one_clean_line_are_dropped() {
        for (value, why) in [
            ("7", "a number"),
            ("[a, b]", "a list"),
            ("\"\"", "empty"),
            ("\"one\\ntwo\"", "two lines"),
            ("\"Made by \\u202Ethe lab\"", "a bidirectional override"),
            ("\"Made by \\u0007 the lab\"", "a control character"),
        ] {
            let yaml = format!("name: x\ndescription: y\nmetadata:\n  credit: {value}\n");
            assert_eq!(skill_credit_in_frontmatter(&yaml), None, "{why}");
        }
        let long = format!(
            "name: x\ndescription: y\nmetadata:\n  credit: \"{}\"\n",
            "x".repeat(600)
        );
        assert_eq!(skill_credit_in_frontmatter(&long), None, "too long");
    }

    #[test]
    fn a_metadata_block_of_another_shape_states_nothing() {
        for yaml in [
            "name: x\ndescription: y\n",
            "name: x\ndescription: y\nmetadata: \"a string\"\n",
            "name: x\ndescription: y\nmetadata:\n  - a\n  - list\n",
            "name: x\ndescription: unquoted: colon\nmetadata:\n  credit: \"z\"\n",
        ] {
            assert_eq!(skill_credit_in_frontmatter(yaml), None, "{yaml}");
        }
    }
}
