import { useState } from 'react';
import { FALLBACK_REGISTRY, type RegistrySkill } from '../baam/registry';
import { Button } from '../ui/button';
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

export function MarketplaceMembers({ members, version }: { members: string[]; version: string }) {
  const [expanded, setExpanded] = useState(false);
  return (
    <section className="flex flex-col gap-2">
      <h4>
        Active skills in the bundled catalog · v{version} · {members.length}
      </h4>
      <ul>
        {(expanded ? members : members.slice(0, 8)).map((name) => (
          <li className="break-words" key={name}>
            {name}
          </li>
        ))}
      </ul>
      {members.length > 8 && (
        <Button
          variant="ghost"
          size="sm"
          aria-expanded={expanded}
          onClick={() => setExpanded((value) => !value)}
        >
          {expanded ? 'Show fewer' : 'Show all ' + members.length}
        </Button>
      )}
    </section>
  );
}
