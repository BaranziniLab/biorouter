import { useEffect, useState } from 'react';
import { Switch } from '../../ui/switch';
import { SettingRow } from '../../ui/setting-row';
import { useConfig } from '../../ConfigContext';
import { fetchSkillCatalog } from '../../skills/useSkillCatalog';
import { cleanCreditText } from '../../baam/credits';
import type { CatalogView } from '../../../api';
import { CONTEXTS, contextConfigKey } from './contexts';
import { settingIdForConfigKey } from '../../../settings/registry.generated';

/**
 * A Context's credit line, from the front matter the daemon read (`metadata.credit` of the
 * built-in skill, or the line a bundle's members agree on), so the words are the skill's own
 * and never written here. Null until the catalog arrives, or when it states none.
 */
export function contextCredit(catalog: CatalogView | null, id: string): string | null {
  if (!catalog) return null;
  const own =
    catalog.skills.find((skill) => skill.name === id && skill.builtin) ??
    catalog.bundles.find((bundle) => bundle.name === id && bundle.builtin);
  return cleanCreditText(own?.credit);
}

/**
 * The shipped skills, as toggles.
 *
 * ⚠ **Default ON, and absence means on.** `?? true` rather than `?? false`:
 * these load today and always have, so a user who has never opened this screen
 * must see no change. Reading a missing key as "off" would silently strip four
 * contexts from every existing install the moment this shipped.
 *
 * ⚠ **Enablement is a plain config key, deliberately NOT
 * `skills-config.json`'s `disabled[]`.** That array is honoured by
 * `handle_load_skill`, which refuses a disabled skill outright, while
 * `prompts/system.md` unconditionally instructs the model to load
 * `about-biorouter`. Routing a Context through it would turn "I don't want this
 * in my sidebar" into "the agent reports a failed skill load on every turn".
 * Off here means not surfaced, not unloadable.
 */
export const ContextsSection = () => {
  const { config, upsert } = useConfig();
  const values = (config ?? {}) as Record<string, unknown>;
  // Where each built-in came from (the owner's rule of 2026-11-27), read from the skills'
  // own front matter. The row has one glyph, so the line is its help's second sentence; the
  // help says less until the catalog arrives, and a failed read leaves it as it was. The
  // curator is named once for the shelf, in the section header's tip (`chat/copy.ts`).
  const [catalog, setCatalog] = useState<CatalogView | null>(null);
  useEffect(() => {
    let cancelled = false;
    fetchSkillCatalog()
      .then((view) => !cancelled && setCatalog(view))
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  const handleToggle = async (id: string, enabled: boolean) => {
    try {
      await upsert(contextConfigKey(id), enabled, false);
    } catch (error) {
      console.error(`Error updating context ${id}:`, error);
    }
  };

  // A fragment: the rows belong directly to the `.biorouter-settings-list` this
  // section mounts into, so they abut and `:last-child` selects the real last
  // row rather than the last row of a nested box. Each switch is named by its
  // row's label and described by the row's help.
  return (
    <>
      {CONTEXTS.map((context) => {
        const stored = values[contextConfigKey(context.id)];
        const enabled = typeof stored === 'boolean' ? stored : true;
        const credit = contextCredit(catalog, context.id);
        return (
          <SettingRow
            data-setting-id={settingIdForConfigKey(contextConfigKey(context.id))}
            key={context.id}
            label={context.label}
            help={credit ? `${context.description} ${credit}` : context.description}
            controlId={`context-${context.id}`}
          >
            <Switch
              checked={enabled}
              onCheckedChange={(checked) => handleToggle(context.id, checked)}
            />
          </SettingRow>
        );
      })}
    </>
  );
};
