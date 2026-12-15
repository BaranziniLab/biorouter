import { useEffect, useState } from 'react';
import type { BaamRegistry, RegistryLoad } from '../baam/registry';
import { Button } from '../ui/button';
import { getExtensionDetails, sharedLoad, skillTopic } from './catalog';
import { rank, titles } from './search';
import type { LibraryItem, LibraryKind } from './types';

type Entry = Pick<
  LibraryItem,
  'name' | 'description' | 'tags' | 'keywords' | 'category' | 'registryId'
>;

async function otherItems(kind: LibraryKind, registry: BaamRegistry): Promise<Entry[]> {
  if (kind === 'workflow') {
    const [{ listSavedWorkflows }, { workflowListing, matchesWorkflowListing }] = await Promise.all(
      [import('../../workflow/workflow_management'), import('../workflows/workflowListing')]
    );
    const workflows = await listSavedWorkflows();
    return [
      ...workflows.map(({ workflow, slash_command }) => ({
        name: workflow.title,
        description: workflow.description,
        keywords: slash_command ? [slash_command, '/' + slash_command] : [],
      })),
      ...(workflows.some((row) => matchesWorkflowListing(row.workflow)) ? [] : [workflowListing]),
    ];
  }
  if (kind === 'skill') {
    const { bundleAbout, fetchSkillCatalog, standaloneSkills, pickerBundles } =
      await import('../skills/useSkillCatalog');
    const [catalog, { CONTEXTS }, { marketplaceDetails }] = await Promise.all([
      fetchSkillCatalog(null),
      import('../settings/contexts/contexts'),
      import('../skills/MarketplaceSkillDetails'),
    ]);
    const local: Entry[] = [
      ...CONTEXTS.map((c) => ({ name: c.label, description: c.description })),
      ...standaloneSkills(catalog).map((s) => ({
        name: s.name,
        description: s.description,
        registryId: s.baam?.registryId,
      })),
      ...pickerBundles(catalog).map((b) => ({
        name: b.displayName,
        description: bundleAbout(b),
        keywords: b.skills,
        registryId: b.baam?.registryId,
      })),
    ];
    return merge(
      local,
      registry.skills.map((s) => ({
        ...s,
        category: skillTopic(s.id, s.category),
        keywords: [...s.keywords, s.type, ...(marketplaceDetails(s)?.members ?? [])],
      }))
    );
  }
  const { getExtensions } = await import('../../api');
  const [{ data }, { listedExtensions }, { bundleListing }, rows] = await Promise.all([
    getExtensions({ throwOnError: true }),
    import('../settings/extensions/ExtensionsSection'),
    import('../extensions/extensionLibrary'),
    window.electron?.extensionUpdateInventory?.().catch(() => []) ?? [],
  ]);
  const local = listedExtensions(data.extensions).map((e) => ({
    name: (e.type === 'builtin' && e.display_name) || e.name,
    description: e.description,
    keywords: [e.name],
    registryId: bundleListing(e, rows, registry, new Map()).entry?.id,
  }));
  return merge(
    local,
    registry.extensions.map((e) => ({
      ...e,
      category: getExtensionDetails(e.id, e.version)?.domain,
      keywords: [e.id, e.extension_name ?? ''],
    }))
  );
}

function merge(local: Entry[], listed: Array<Entry & { id: string }>) {
  const byId = new Map(listed.map((entry) => [entry.id, entry]));
  const owned = local.map((item) => {
    const listing = item.registryId ? byId.get(item.registryId) : undefined;
    if (!listing) return item;
    byId.delete(listing.id);
    return {
      ...listing,
      ...item,
      keywords: [...(listing.keywords ?? []), ...(item.keywords ?? [])],
    };
  });
  return [...owned, ...byId.values()];
}

export interface CrossProps {
  kind: LibraryKind;
  load?: RegistryLoad | null;
  query: string;
  navigate: (kind: LibraryKind, query: string) => void;
}

export function CrossMatches({ kind, load, query, navigate }: CrossProps) {
  const [others, setOthers] = useState<Array<[LibraryKind, Entry[]]>>([]);
  useEffect(() => {
    let active = true;
    async function collect() {
      const { registry } = load ?? (await sharedLoad());
      const kinds = (Object.keys(titles) as LibraryKind[]).filter((k) => k !== kind);
      const entries = await Promise.all(
        kinds.map(
          async (k) => [k, await otherItems(k, registry).catch(() => [])] as [LibraryKind, Entry[]]
        )
      );
      if (active) setOthers(entries);
    }
    void collect().catch(() => {
      if (active) setOthers([]);
    });
    return () => {
      active = false;
    };
  }, [kind, load]);
  const counts = others
    .map(([key, rows]) => ({ key, count: rank(rows, query).length }))
    .filter((row) => row.count);
  if (!counts.length) return null;
  return (
    <div className="br-library-note">
      Also matching{' '}
      {counts.map(({ key, count }) => (
        <Button variant="link" size="sm" key={key} onClick={() => navigate(key, query)}>
          {titles[key]} ({count})
        </Button>
      ))}
    </div>
  );
}
