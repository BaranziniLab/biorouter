import type { CatalogSkill, CatalogView } from '../../../api';
import { SKILLS_COPY } from '../../skills/copy';
import {
  bundleAbout,
  bundleChoice,
  bundleMembers,
  pickerBundles,
  skillChoice,
  standaloneSkills,
} from '../../skills/useSkillCatalog';
import type { WorkflowResourceItem } from './WorkflowResourcePicker';

const skillItem = (skill: CatalogSkill): WorkflowResourceItem => ({
  id: skillChoice(skill),
  label: skill.name,
  description: skill.description,
});

/** The skills a workflow can carry, each saved by its `choice`: a bundle with its own inside it. */
export function skillResourceItems(view: CatalogView): WorkflowResourceItem[] {
  const bundles = pickerBundles(view).map((bundle): WorkflowResourceItem => {
    const members = bundleMembers(view, bundle).map(skillItem);
    return {
      id: bundleChoice(bundle),
      label: bundle.displayName,
      description: [SKILLS_COPY.bundleSummary(bundle.skills.length), bundleAbout(bundle)]
        .filter(Boolean)
        .join(' · '),
      members: members.length ? members : undefined,
    };
  });
  return [...bundles, ...standaloneSkills(view).map(skillItem)];
}
