import { FALLBACK_REGISTRY, type RegistrySkill } from '../baam/registry';
import snapshot from './marketplaceSkills.json';

const listings = new Map(FALLBACK_REGISTRY.skills.map((item) => [item.id, item]));
const details = new Map<string, { version: string; path: string; members: string[] }>(
  Object.entries(snapshot.skills)
);

// Registry download URLs are stable across releases. Never describe the bundled
// metadata as a live version or use it to make an install or update decision.
export function marketplaceDetails(skill: RegistrySkill) {
  const known = listings.get(skill.id);
  if (
    !known ||
    known.download !== skill.download ||
    known.type !== skill.type ||
    known.description !== skill.description ||
    known.name !== skill.name
  )
    return;
  const reference = details.get(skill.id);
  if (!reference) return;
  return {
    ...reference,
    sourceUrl:
      'https://github.com/BaranziniLab/biorouter-skills/tree/' +
      snapshot.commit +
      '/' +
      reference.path.split('/').map(encodeURIComponent).join('/'),
  };
}
