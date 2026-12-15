import { useCallback, useEffect, useState } from 'react';
import { loadRegistry, type RegistryLoad } from '../baam/registry';
import descriptions from './extensionDetails.json';
import skillTopics from './skillTopics.json';
import type { LibraryKind } from './types';

interface ExtensionDetails {
  version: string;
  domain: string;
  what: string;
  needs?: string;
  tools?: string[];
  asks?: string[];
  sources?: string[];
}

// Editorial content ships with the app and never supplies code, URLs or policy.
const details = new Map<string, ExtensionDetails>(Object.entries(descriptions));
export function getExtensionDetails(id: string, version?: string) {
  const entry = details.get(id);
  return version && version !== entry?.version ? undefined : entry;
}

const filed = new Map<string, string>();
/** Where each skill stands in its topic: the map lists the usual first choices first. */
export const topicOrder = new Map<string, number>();
for (const [topic, ids] of Object.entries(skillTopics.topics))
  for (const id of ids) {
    filed.set(id, topic);
    topicOrder.set(id, topicOrder.size);
  }
const byCategory = new Map<string, string>(Object.entries(skillTopics.fallback));

/** The topic a skill is listed under. One the map does not know yet goes by its BAAM category. */
export function skillTopic(id?: string, category?: string) {
  return filed.get(id ?? '') ?? byCategory.get(category ?? '') ?? category;
}

/** The listings a long marketplace opens on, best first; the page shows those not yet installed. */
export const startHere: Partial<Record<LibraryKind, string[]>> = skillTopics.startHere;

let pending: Promise<RegistryLoad> | null = null;

function strings(values: string[]) {
  return Array.isArray(values) ? values.filter((value) => typeof value === 'string') : [];
}

// loadRegistry has already taught the private set from the full document. Validate
// presentation fields independently so malformed optional prose cannot break a page.
export function presentableLoad(load: RegistryLoad): RegistryLoad {
  const { registry } = load;
  const hasText = (...values: string[]) => values.every((value) => typeof value === 'string');
  return {
    ...load,
    registry: {
      ...registry,
      skills: registry.skills
        .filter(
          (s) =>
            s && hasText(s.id, s.name, s.description, s.category, s.type, s.download, s.filename)
        )
        .map((s) => ({
          ...s,
          tags: strings(s.tags),
          keywords: strings(s.keywords),
          license: typeof s.license === 'string' ? s.license : undefined,
        })),
      extensions: registry.extensions
        .filter(
          (e) =>
            e &&
            hasText(
              e.id,
              e.name,
              e.organization,
              e.version,
              e.description,
              e.download,
              e.filename,
              e.github
            ) &&
            (e.extension_name === undefined || typeof e.extension_name === 'string') &&
            (e.affiliation === undefined ||
              (Array.isArray(e.affiliation) &&
                e.affiliation.length > 0 &&
                e.affiliation.every((id) => typeof id === 'string')))
        )
        .map((e) => ({
          ...e,
          tags: strings(e.tags),
          license: typeof e.license === 'string' ? e.license : undefined,
        })),
    },
  };
}

export function sharedLoad() {
  if (!pending)
    pending = loadRegistry()
      .then(presentableLoad)
      .finally(() => {
        pending = null;
      });
  return pending;
}

export function useLibraryRegistry() {
  const [load, setLoad] = useState<RegistryLoad | null>(null);
  const [loading, setLoading] = useState(true);
  const [generation, setGeneration] = useState(0);
  const refresh = useCallback(() => setGeneration((n) => n + 1), []);
  useEffect(() => {
    let active = true;
    setLoading(true);
    void sharedLoad()
      .then(
        (result) => {
          if (active) setLoad(result);
        },
        () => {
          if (active) setLoad(null);
        }
      )
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [generation]);
  return { load, loading, refresh };
}
