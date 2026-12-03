use super::{shipped_skills, skills_root, Skill};
use crate::config::paths::Paths;

struct Asset {
    name: &'static str,
    text: &'static str,
}

struct SkillAssets {
    name: &'static str,
    bundle: Option<&'static str>,
    assets: &'static [Asset],
}

const SHIPPED: &[SkillAssets] = &[SkillAssets {
    name: "develop-biorouter-skill",
    bundle: None,
    assets: &[Asset {
        name: "references/supporting-files.md",
        text: include_str!("builtin_skills/develop-biorouter-skill/references/supporting-files.md"),
    }],
}];

fn for_skill(skill: &Skill, source: &str) -> Option<&'static SkillAssets> {
    let root = skills_root(&Paths::config_dir());
    if skill.source_root != root {
        return None;
    }

    SHIPPED.iter().find(|entry| {
        let parent = entry
            .bundle
            .map_or_else(|| root.clone(), |bundle| root.join(bundle));
        entry.name == skill.metadata.name
            && entry.bundle == skill.bundle_name.as_deref()
            && parent.join(entry.name) == skill.directory
            && shipped_skills().any(|(name, text)| *name == entry.name && *text == source)
    })
}

pub(super) fn append_text(skill: &mut Skill, source: &str) {
    if let Some(entry) = for_skill(skill, source) {
        skill.body.push_str("\n\n## Shipped supporting files");
        for asset in entry.assets {
            skill.body.push_str("\n\n### ");
            skill.body.push_str(asset.name);
            skill.body.push_str("\n\n");
            skill.body.push_str(asset.text);
        }
    }
}
