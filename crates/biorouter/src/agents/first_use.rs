use std::collections::{BTreeMap, BTreeSet};

use biorouter_mcp::DETAILED_USAGE_GUIDE_SEPARATOR;

use super::extension::ExtensionInfo;

#[derive(Clone, Debug, Default)]
pub(super) struct GuideSet(BTreeMap<String, Guide>);

#[derive(Clone, Debug)]
struct Guide {
    text: String,
    tools: BTreeSet<String>,
}

impl GuideSet {
    pub(super) fn extract(
        opted_in: &BTreeSet<String>,
        extensions: &mut [ExtensionInfo],
        supports_projection: bool,
        code_execution_active: bool,
    ) -> Self {
        let mut guides = Self::default();
        if !supports_projection {
            return guides;
        }
        for info in extensions {
            if info.withheld_note.is_some() || !opted_in.contains(&info.name) {
                continue;
            }
            let roster = if code_execution_active {
                &info.available_tools
            } else {
                &info.directly_callable_tools
            };
            if roster.is_empty() {
                continue;
            }
            let Some((short, guide)) = info.instructions.split_once(DETAILED_USAGE_GUIDE_SEPARATOR)
            else {
                continue;
            };
            if short.trim().is_empty() || guide.trim().is_empty() {
                continue;
            }
            let tools = roster
                .iter()
                .map(|tool| format!("{}__{tool}", info.name))
                .collect();
            guides.insert(info.name.clone(), guide.to_owned(), tools);
            info.instructions = short.to_owned();
        }
        guides
    }

    pub(super) fn insert(&mut self, key: String, text: String, tools: BTreeSet<String>) {
        self.0.insert(key, Guide { text, tools });
    }

    pub(super) fn owner(&self, canonical_tool: &str) -> Option<&str> {
        let (name, _) = canonical_tool.split_once("__")?;
        let (key, guide) = self.0.get_key_value(name)?;
        guide.tools.contains(canonical_tool).then_some(key)
    }

    pub(super) fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(|guide| guide.text.as_str())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn retain(&mut self, mut allowed: impl FnMut(&str) -> bool) {
        self.0.retain(|key, _| allowed(key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::extension::{ExtensionClassification, ExtensionInfo};

    #[test]
    fn guides_follow_opt_in_effective_roster_and_projection_support() {
        fn info(name: &str) -> ExtensionInfo {
            let mut info = ExtensionInfo::classified(
                name,
                &format!(
                    "Short{separator}Details",
                    separator = DETAILED_USAGE_GUIDE_SEPARATOR
                ),
                false,
                ExtensionClassification::Capability,
            );
            info.available_tools = vec!["direct".into(), "script".into()];
            info.directly_callable_tools = vec!["direct".into()];
            info
        }

        let mut extensions = [
            info("adopter"),
            info("external"),
            info("empty"),
            info("withheld"),
        ];
        extensions[2].available_tools.clear();
        extensions[2].directly_callable_tools.clear();
        extensions[3].withheld_note = Some("Waiting".into());
        let opted_in = BTreeSet::from(["adopter".into(), "empty".into(), "withheld".into()]);

        let mut bridge = extensions.clone();
        assert!(GuideSet::extract(&opted_in, &mut bridge, false, true).is_empty());
        assert_eq!(bridge[0].instructions, extensions[0].instructions);

        let guides = GuideSet::extract(&opted_in, &mut extensions, true, true);
        assert_eq!(extensions[0].instructions, "Short");
        assert!(extensions[1..]
            .iter()
            .all(|info| info.instructions.contains("Details")));
        assert_eq!(guides.get("adopter"), Some("Details"));
        assert_eq!(guides.owner("adopter__direct"), Some("adopter"));
        assert_eq!(guides.owner("adopter__script"), Some("adopter"));
        assert_eq!(guides.owner("adopter__script_suffix"), None);
        assert_eq!(guides.owner("external__direct"), None);

        let guides = GuideSet::extract(&opted_in, &mut bridge, true, false);
        assert_eq!(guides.owner("adopter__direct"), Some("adopter"));
        assert_eq!(guides.owner("adopter__script"), None);
    }
}
