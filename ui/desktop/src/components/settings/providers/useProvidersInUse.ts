import { useEffect, useState } from 'react';
import { useConfig } from '../../ConfigContext';
import { CREW_TASK_MODEL_KEY, parseTaskModel } from '../../crew/state/crewTaskModel';
import { WORKER_PROVIDER_KEY } from '../models/subcomponents/DefaultWorkerModelRow';

export interface ProvidersInUse {
  /** `BIOROUTER_PROVIDER`: `undefined` until read, `null` when nothing is bound. */
  configuredProvider: string | null | undefined;
  /** The providers of the default worker model and of the model Crew tasks start on. */
  alsoInUse: readonly string[];
}

/**
 * Which providers Biorouter starts on, read once when a catalog's page mounts: the bound one picks
 * the opening tab (`defaultCatalogTab`), and all of them lead their sections (`providerFold.ts`).
 * A key that cannot be read counts as unset: the cost is a plainer opening, not an error.
 */
export function useProvidersInUse(): ProvidersInUse {
  const { read } = useConfig();
  const [inUse, setInUse] = useState<ProvidersInUse>({
    configuredProvider: undefined,
    alsoInUse: [],
  });
  useEffect(() => {
    let cancelled = false;
    const value = (key: string) => Promise.resolve(read(key, false)).catch(() => null);
    const text = (raw: unknown) => (typeof raw === 'string' && raw.trim()) || null;
    // Together, so the rows are arranged once with everything known.
    void Promise.all([
      value('BIOROUTER_PROVIDER'),
      value(WORKER_PROVIDER_KEY),
      value(CREW_TASK_MODEL_KEY),
    ]).then(([bound, worker, crew]) => {
      if (cancelled) return;
      setInUse({
        configuredProvider: text(bound),
        alsoInUse: [text(worker), parseTaskModel(crew)?.provider ?? null].filter(
          (name): name is string => name !== null
        ),
      });
    });
    return () => {
      cancelled = true;
    };
    // Once per page: a later answer could not move the rows anyway (`useProviderFolds`).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return inUse;
}
