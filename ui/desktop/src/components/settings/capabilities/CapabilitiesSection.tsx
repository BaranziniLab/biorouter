import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useSearchParams } from 'react-router-dom';
import { InfoTip, useInfoTipId } from '../../ui/info-tip';
import { toastError } from '../../../toasts';
import { Switch, type SwitchProps } from '../../ui/switch';
import { SettingRow, settingLabelId } from '../../ui/setting-row';
import {
  CopilotSetupPanel,
  CopilotSetupTrigger,
  useCopilotSetup,
} from '../../copilot/CopilotSetup';
import { useConfig, FixedExtensionEntry } from '../../ConfigContext';
import { nameToKey } from '../extensions/utils';
import { toggleExtensionDefault } from '../extensions';
import { CAPABILITIES, CapabilityMeta, yieldsToPersonsOwn } from './capabilities';
import { SETTINGS_REGISTRY, settingIdForCapability } from '../../../settings/registry.generated';

/** The extension key Biorouter Copilot kept for config compatibility. */
const COPILOT_KEY = 'computercontroller';

interface CapabilityItemProps {
  meta: CapabilityMeta;
  entry?: FixedExtensionEntry;
  onToggle: (entry: FixedExtensionEntry) => Promise<void>;
}

/**
 * A switch with something before it. `SettingRow` hands its one child the id, the label's
 * `aria-labelledby` and the help's `aria-describedby`; this passes all three to the switch and
 * leaves the extra control (Biorouter Copilot's "Check setup") outside that naming.
 */
function SwitchWithLead({ lead, ...switchProps }: SwitchProps & { lead: React.ReactNode }) {
  return (
    <div className="flex items-center gap-3">
      {lead}
      <Switch {...switchProps} />
    </div>
  );
}

function useCapabilityToggle(
  entry: FixedExtensionEntry | undefined,
  onToggle: CapabilityItemProps['onToggle']
) {
  const [isToggling, setIsToggling] = useState(false);
  const handleToggle = async () => {
    if (!entry || isToggling) return;
    setIsToggling(true);
    try {
      await onToggle(entry);
    } finally {
      setIsToggling(false);
    }
  };
  return { isToggling, handleToggle };
}

// ⚠ **No state-dependent fill.** A capability row used to paint
// `bg-background-medium/70` while its switch was ON, which turned a ruled
// list into a striped one and said the state a second time in a weaker
// language. It was also inverted: `.biorouter-settings-row:hover` is
// unlayered and beats a `@layer utilities` background, so pointing at an ON
// row dropped its fill from 70% to 38% and the row visibly LIGHTENED. The
// switch states the state.
//
// The row is a `SettingRow`: the capability's name, help describing what it
// does, and the switch, which the row names (`aria-labelledby`) and describes
// (`aria-describedby`), so the name never reads "Toggle …".
function CapabilityItem({ meta, entry, onToggle }: CapabilityItemProps) {
  const { isToggling, handleToggle } = useCapabilityToggle(entry, onToggle);
  const enabled = entry ? entry.enabled : meta.defaultEnabled;

  return (
    <SettingRow
      data-setting-id={settingIdForCapability(meta.key)}
      label={meta.label}
      help={meta.description}
      helpDisplay={meta.key === 'models' || meta.key === 'decisions' ? 'tip' : 'hidden'}
      controlId={`capability-${meta.key}`}
    >
      <Switch checked={enabled} onCheckedChange={handleToggle} disabled={!entry || isToggling} />
    </SettingRow>
  );
}

/**
 * Biorouter Copilot's row. "Check setup" is the row's trailing button and its result is a block
 * AFTER the row, never inside it: a result of several lines used to swell the row and take its
 * hover wash, with the switch centred against a paragraph.
 */
function CopilotCapabilityItem({ meta, entry, onToggle }: CapabilityItemProps) {
  const { isToggling, handleToggle } = useCapabilityToggle(entry, onToggle);
  const enabled = entry ? entry.enabled : meta.defaultEnabled;
  const setup = useCopilotSetup();
  const controlId = `capability-${meta.key}`;

  return (
    <>
      <SettingRow
        data-setting-id={settingIdForCapability(meta.key)}
        label={meta.label}
        help={meta.description}
        controlId={controlId}
      >
        <SwitchWithLead
          lead={<CopilotSetupTrigger setup={setup} describedBy={settingLabelId(controlId)} />}
          checked={enabled}
          onCheckedChange={handleToggle}
          disabled={!entry || isToggling}
        />
      </SettingRow>
      <CopilotSetupPanel setup={setup} />
    </>
  );
}

function useCapabilityDefaults() {
  const { extensionsList, addExtension, getExtensions } = useConfig();

  const entriesByKey = useMemo(() => {
    const map = new Map<string, FixedExtensionEntry>();
    for (const ext of extensionsList) {
      map.set(nameToKey(ext.name), ext);
    }
    return map;
  }, [extensionsList]);

  const handleToggle = useCallback(
    async (entry: FixedExtensionEntry) => {
      try {
        await toggleExtensionDefault({
          toggle: entry.enabled ? 'toggleOff' : 'toggleOn',
          extensionConfig: entry,
          addToConfig: addExtension,
          itemKind: 'capability',
        });
      } catch {
        // The extension writer reports refusals. Refresh even if the write was interrupted.
      }
      try {
        await getExtensions(true);
      } catch {
        toastError({ title: entry.name, msg: 'Could not refresh the settings for new chats.' });
      }
    },
    [addExtension, getExtensions]
  );

  return { extensionsList, entriesByKey, handleToggle };
}

export const PAGE_CAPABILITIES = [
  'skills',
  'knowledge',
  'agent_drafter',
  'extensionmanager',
  'crew',
  'models',
  'decisions',
] as const;
type PageCapability = (typeof PAGE_CAPABILITIES)[number];

// Dictionary has a separate, policy-gated writer in DictionarySettingsRows.
export const ADVANCED_CAPABILITIES = CAPABILITIES.filter(
  ({ key }) => key !== 'dictionary' && !PAGE_CAPABILITIES.some((name) => name === key)
);

function PageSwitch({ meta, entry, onToggle }: CapabilityItemProps) {
  const { isToggling, handleToggle } = useCapabilityToggle(entry, onToggle);
  const helpId = useInfoTipId();
  const id = settingIdForCapability(meta.key)!;
  const controlId = `capability-${meta.key}`;
  const button = useRef<HTMLButtonElement>(null);
  const [params] = useSearchParams();
  const requested = params.get('section') === SETTINGS_REGISTRY[id].section;
  const loaded = Boolean(entry);
  useEffect(() => {
    if (requested && loaded) button.current?.focus();
  }, [requested, loaded]);
  const help = `${meta.label} for new chats. ${meta.description}`;
  return (
    <div data-setting-id={id} className="flex shrink-0 items-center gap-1 text-label">
      <label htmlFor={controlId}>New chats</label>
      <InfoTip id={helpId} label={`${meta.label} for new chats`} help={help} side="bottom" />
      <Switch
        ref={button}
        id={controlId}
        aria-label={`New chats with ${meta.label}`}
        aria-describedby={helpId}
        checked={entry?.enabled ?? meta.defaultEnabled}
        onCheckedChange={handleToggle}
        disabled={!entry || isToggling}
      />
    </div>
  );
}

export function CapabilityDefault({ capability }: { capability: PageCapability }) {
  const { extensionsList, entriesByKey, handleToggle } = useCapabilityDefaults();
  const meta = CAPABILITIES.find((item) => item.key === capability)!;
  if (yieldsToPersonsOwn(meta, extensionsList, extensionsList)) return null;
  const props = { meta, entry: entriesByKey.get(meta.key), onToggle: handleToggle };
  if (capability === 'models' || capability === 'decisions') {
    return <CapabilityItem {...props} meta={{ ...meta, label: `${meta.label} for new chats` }} />;
  }
  return <PageSwitch {...props} />;
}

export const CapabilitiesSection = () => {
  const { extensionsList, entriesByKey, handleToggle } = useCapabilityDefaults();
  // A fragment, not a `space-y-1` wrapper: the rows belong directly to the
  // `.biorouter-settings-list` this section mounts into, so they abut and
  // `:last-child` selects the real last row instead of the last row of a nested
  // box. Nothing here draws a line: Settings switches the row's rule off by
  // scope (R-27), and a row is told apart by its rhythm and its hover fill.
  return (
    <>
      {ADVANCED_CAPABILITIES.filter(
        (meta) => !yieldsToPersonsOwn(meta, extensionsList, extensionsList)
      ).map((meta) => {
        const Item = meta.key === COPILOT_KEY ? CopilotCapabilityItem : CapabilityItem;
        return (
          <Item
            key={meta.key}
            meta={meta}
            entry={entriesByKey.get(meta.key)}
            onToggle={handleToggle}
          />
        );
      })}
    </>
  );
};
