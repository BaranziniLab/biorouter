import { useSyncExternalStore } from 'react';
import { setSessionSkills } from '../../api';
import { toastService } from '../../toasts';
import { userActionHeaders } from '../../utils/userAction';
import { useConfig } from '../ConfigContext';
import { contextIsOn } from '../settings/contexts/contexts';
import { APPROVAL_MODE_KEY, approvalModeFromConfig } from '../settings/mode/storedSettings';
import {
  errorText,
  skillCatalogToggleKey,
  type SkillCatalogState,
} from '../skills/useSkillCatalog';
import { MODEL_COPY, SKILLS_COPY } from './copy';

/** The Multiplex Context's id (`contexts.ts`), which is also the key a chat's choice is saved by. */
const MULTIPLEX = 'multiplex';

/**
 * What a person chose before the chat exists, by the scope the effort draft uses. Nothing kept is
 * the default, so a draft never writes that default.
 */
const drafts = new Map<string, boolean>();
const listeners = new Set<() => void>();

export function getMultiplexDraft(scope: string): boolean | undefined {
  return drafts.get(scope);
}

export function setMultiplexDraft(scope: string, on: boolean | undefined): void {
  if (on === undefined) drafts.delete(scope);
  else drafts.set(scope, on);
  listeners.forEach((listener) => listener());
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function showNotSaved(reason: string | undefined): void {
  toastService.error({
    title: SKILLS_COPY.updateFailedTitle,
    msg: SKILLS_COPY.updateFailed(reason ?? 'the request failed.'),
  });
}

/**
 * Saves the draft sent with a new chat as that chat's own choice. Await it before the first
 * message goes. It never throws: a refusal is shown, and the message still goes.
 */
export async function adoptMultiplexDraft(
  scope: string,
  sessionId: string,
  submitted: boolean | undefined
): Promise<void> {
  if (submitted === undefined) return;
  // A choice made while the chat was being created belongs to the next one.
  if (getMultiplexDraft(scope) === submitted) setMultiplexDraft(scope, undefined);
  try {
    await setSessionSkills({
      body: {
        sessionId,
        add: submitted ? [MULTIPLEX] : [],
        remove: submitted ? [] : [MULTIPLEX],
      },
      headers: await userActionHeaders(),
      throwOnError: true,
    });
  } catch (error) {
    showNotSaved(errorText(error));
  }
}

export interface MultiplexSwitch {
  on: boolean;
  /** Why it cannot be switched here, or `null`. */
  unavailable: string | null;
  set: (on: boolean) => void;
}

/**
 * The model menu's Multiplex switch. In a chat it is the chat's own choice, the one the `+` menu's
 * Multiplex row writes through the same `catalog`. Before one it is a draft over the default.
 */
export function useMultiplexSwitch(
  sessionId: string | null,
  scope: string | undefined,
  catalog: SkillCatalogState | undefined
): MultiplexSwitch | null {
  const { config } = useConfig();
  const draft = useSyncExternalStore(subscribe, () => (scope ? drafts.get(scope) : undefined));
  const row = catalog?.contexts.find(({ context }) => context.id === MULTIPLEX);
  if (!scope || !catalog || !row) return null;
  const { context, entry } = row;
  // Until the catalog has answered, nothing true can be said about it.
  if (!entry && catalog.generation === 0) return null;

  const byDefault = entry?.enabled ?? contextIsOn(config, context);
  return {
    on: sessionId ? (entry?.enabled ?? false) : (draft ?? byDefault),
    unavailable: !entry
      ? SKILLS_COPY.contextUnavailable
      : approvalModeFromConfig(config?.[APPROVAL_MODE_KEY]) !== 'auto'
        ? MODEL_COPY.multiplexNeedsAutonomous
        : null,
    set: (on) => {
      if (!sessionId) {
        setMultiplexDraft(scope, on === byDefault ? undefined : on);
      } else if (entry) {
        void catalog.setEnabled([skillCatalogToggleKey(entry)], on).then((result) => {
          if (!result.ok) showNotSaved(result.error);
        });
      }
    },
  };
}
