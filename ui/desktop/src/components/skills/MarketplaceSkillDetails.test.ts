import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { expect, it } from 'vitest';
import { FALLBACK_REGISTRY } from '../baam/registry';
import { marketplaceDetails } from './MarketplaceSkillDetails';
import snapshot from './marketplaceSkills.json';

type CatalogItem = {
  id: string;
  path: string;
  version: string;
  status: string;
  components?: Record<string, { name?: string; status: string }>;
};

it('keeps the bounded Skills reference in sync with active catalog entries and members', () => {
  const file = resolve(__dirname, '../../../../../landing/catalog/skills.json');
  const catalog = JSON.parse(readFileSync(file, 'utf8')) as {
    source_commit: string;
    items: CatalogItem[];
  };
  const skills = Object.fromEntries(
    catalog.items
      .filter((item) => item.status === 'active')
      .map((item) => [
        item.id,
        {
          version: item.version,
          path: item.path,
          members: Object.entries(item.components ?? {})
            .filter(([, member]) => member.status === 'active')
            .map(([key, member]) => member.name || key),
        },
      ])
  );
  expect(snapshot).toEqual({ commit: catalog.source_commit, skills });
});

it('withdraws the reference on a changed listing', () => {
  const example = FALLBACK_REGISTRY.skills.find((skill) => skill.id === 'single-cell')!;
  expect(marketplaceDetails(example)?.members.length).toBeGreaterThan(0);
  expect(marketplaceDetails({ ...example, description: 'Changed' })).toBeUndefined();
  expect(
    marketplaceDetails({ ...example, download: 'https://example.com/other.zip' })
  ).toBeUndefined();
});
