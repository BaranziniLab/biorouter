import { useEffect, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { Brain, Check, ChevronDown } from '../../icons/app-icons';
import type { ProviderDetails } from '../../../api';
import type { ModelRef } from '../../../api/types.gen';
import { useConfig } from '../../ConfigContext';
import { Button } from '../../ui/button';
import { EmptyState } from '../../ui/empty-state';
import { InfoTip } from '../../ui/info-tip';
import { Spinner } from '../../ui/spinner';
import { Popover, PopoverContent, PopoverTrigger } from '../../ui/popover';
import { Tooltip, TooltipContent, TooltipTrigger } from '../../ui/Tooltip';
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from '../../ui/command';
import { modelDisplayName } from '../../bottom_menu/modelLabel';
import { providerModelUpdates } from '../../settings/models/modelInterface';
import {
  getOrderedProviderGroups,
  type OrderedProviderGroup,
} from '../../settings/providers/providerOrdering';
import { knowledgeCopy } from '../copy';

interface Props {
  /** `null` when no model could be resolved — the trigger says so instead of naming a vendor. */
  value: ModelRef | null;
  /**
   * Why `value` is null, when it is. "No model configured" is a verdict on the
   * user's setup, and it is wrong in the other two states: `loading` is an
   * answer still in flight, and `unavailable` is a knowledge base whose manifest
   * could not be read — neither is the user's configuration to fix.
   *
   * A fourth state, `unsupported`, is gone (#109): it meant "the configured
   * model is a coding agent, which a knowledge macro cannot drive", and that is
   * no longer true.
   */
  valueState?: 'resolved' | 'loading' | 'unavailable';
  onChange: (v: ModelRef) => void;
  disabled?: boolean;
  saving?: boolean;
}

interface ProviderModelsSection extends OrderedProviderGroup {
  modelsByProvider: Record<string, string[]>;
}

/**
 * The empty popover (ui-spec §4.12 #8) — and it has two meanings, not one.
 *
 * ⚠ Its own component, and rendered only inside the OPEN popover, because
 * `useNavigate` throws outside a router. Hoisting the hook to the picker would
 * make the picker un-renderable in every test that does not wrap it in a
 * `MemoryRouter` — and the picker is rendered for real by `IngestPanel.test.tsx`,
 * which is one of the suites §9 says this pass must not break.
 *
 * ⚠ **"No models available / Configure a provider in Settings." is a verdict on
 * the user's setup, and it is false for the excluded-only user.** They have a
 * provider, it is configured, it is working, and it is bound to their chat
 * composer — it simply cannot carry the tool calls a digest is made of. Left
 * unchanged, that headline sat directly above the footer note explaining that
 * the provider they configured is fine, so the popover was telling them both
 * things at once in the same 256px box: go set one up, and the one you set up
 * works. The action is the same in both branches (Settings really is the way
 * out — they do need a second provider), so what has to change is only the
 * claim about what is wrong.
 *
 * The reason is deliberately NOT repeated here. The footer note is the one
 * place that names which providers were left out and says they still work in
 * chat, and it renders in this branch too; saying it twice in a popover this
 * small is how a correction turns back into noise.
 */
function NoModelsAvailable() {
  const navigate = useNavigate();
  return (
    <EmptyState
      compact
      icon={Brain}
      title="No models available"
      description="Configure a provider in Settings."
      actions={
        <Button
          type="button"
          variant="secondary"
          onClick={() => navigate('/settings', { state: { section: 'models' } })}
        >
          Open settings
        </Button>
      }
    />
  );
}

/**
 * Which model digests staged sources (ui-spec §4.0, §4.4).
 *
 * ⚠ **A `Popover` + searchable list, not a second 760px modal.** Choosing a
 * model from a rail footer is a picker interaction; the dialog it used to open
 * was the same width as the KB manager and covered the rail it was launched
 * from. It is also not a `DropdownMenu`: a menu's typeahead fights a nested text
 * field for every keystroke (see `components/ui/command.tsx`).
 *
 * The trigger takes the KB selector's chrome exactly (§4.1) — one Select shape
 * for both selectors in this rail. The footer says what the pick is for in one
 * line ("Used for digests, not chat"), with the rest in an InfoTip.
 */
export function IngestModelPicker({
  value,
  valueState = 'resolved',
  onChange,
  disabled = false,
  saving = false,
}: Props) {
  const { getProviders, getProviderModels } = useConfig();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [sections, setSections] = useState<ProviderModelsSection[] | null>(null);
  const [providerDisplayNames, setProviderDisplayNames] = useState<Record<string, string>>({});

  useEffect(() => {
    const controller = new AbortController();
    if (!open) setSections(null);
    void (async () => {
      try {
        const providers = await getProviders(false);
        if (controller.signal.aborted) return;
        const allConfigured = providers.filter((provider) => provider.is_configured);
        const names = allConfigured.reduce<Record<string, string>>((acc, provider) => {
          acc[provider.name] = provider.metadata.display_name ?? provider.name;
          return acc;
        }, {});
        setProviderDisplayNames(names);
        if (!open) return;

        // #109: every configured provider is offered. `claude_code` and `codex`
        // used to be filtered out here because a macro handed them tools their
        // provider discarded — they now receive them over the MCP bridge like
        // any other tool call, and a provider that genuinely cannot carry tools
        // is refused by the daemon before a model run is spent rather than
        // guessed at by name in a renderer.
        const configuredProviders = allConfigured;

        for await (const modelResults of providerModelUpdates(
          configuredProviders,
          getProviderModels,
          controller.signal
        )) {
          if (controller.signal.aborted) return;
          const availableModelsByProvider = modelResults.reduce<Record<string, string[]>>(
            (acc, { provider, models }) => {
              const availableModels = (models ?? []).filter(Boolean);
              if (availableModels.length > 0) {
                acc[provider.name] = availableModels;
              }
              return acc;
            },
            {}
          );

          const availableProviders = configuredProviders.filter(
            (provider) => (availableModelsByProvider[provider.name] ?? []).length > 0
          );
          const orderedSections = getOrderedProviderGroups(availableProviders)
            .map((section) => {
              const sectionProviders = section.providers.filter(
                (provider) => (availableModelsByProvider[provider.name] ?? []).length > 0
              );
              return {
                ...section,
                providers: sectionProviders,
                modelsByProvider: sectionProviders.reduce<Record<string, string[]>>(
                  (acc, provider) => {
                    acc[provider.name] = availableModelsByProvider[provider.name] ?? [];
                    return acc;
                  },
                  {}
                ),
              };
            })
            .filter((section) => section.providers.length > 0);

          setSections(orderedSections);
        }
      } catch (err) {
        if (controller.signal.aborted) return;
        console.warn('IngestModelPicker: failed to load providers', err);
        setSections([]);
      }
    })();
    return () => controller.abort();
  }, [getProviderModels, getProviders, open]);

  const hasModels = !!sections?.length;
  const currentProviderLabel = value
    ? (providerDisplayNames[value.provider] ?? value.provider)
    : '';
  // The model's name as the composer's chip says it ("GPT-5.5", T1 F2). The provider is in the
  // accessible name and the full id in the Tooltip, which is where the 45px the old "MODEL" label
  // took used to go: at 268px the name no longer truncates to "Versa API Azure / g…". The
  // accessible name says the shown name, so a person who says what they see reaches the button.
  const shownModel = value ? modelDisplayName(value.model) : '';
  const triggerLabel = value
    ? shownModel
    : valueState === 'loading'
      ? 'Loading model…'
      : valueState === 'unavailable'
        ? 'Knowledge base unavailable'
        : 'No model configured';
  const triggerName = value
    ? knowledgeCopy.ingest.modelTriggerName(shownModel, currentProviderLabel)
    : knowledgeCopy.ingest.modelName;

  const needle = query.trim().toLowerCase();
  function matches(provider: ProviderDetails, model: string): boolean {
    if (!needle) return true;
    const label = providerDisplayNames[provider.name] ?? provider.name;
    return (
      model.toLowerCase().includes(needle) ||
      modelDisplayName(model).toLowerCase().includes(needle) ||
      provider.name.toLowerCase().includes(needle) ||
      label.toLowerCase().includes(needle)
    );
  }

  const visibleRows = (sections ?? []).flatMap((section) =>
    section.providers.flatMap((provider) =>
      (section.modelsByProvider[provider.name] ?? [])
        .filter((model) => matches(provider, model))
        .map((model) => ({ provider, model }))
    )
  );

  return (
    <Popover open={open} onOpenChange={(next) => (disabled ? undefined : setOpen(next))}>
      <Tooltip>
        <TooltipTrigger asChild>
          <PopoverTrigger asChild>
            <button
              data-testid="knowledge-model-picker-trigger"
              type="button"
              disabled={disabled}
              aria-label={triggerName}
              aria-expanded={open}
              className="br-fill-rest br-fill-hover biorouter-focus-surface flex h-control-md w-full items-center gap-2 rounded-element border border-transparent px-3 text-left text-label transition-[color,background-color,border-color,box-shadow] disabled:cursor-not-allowed disabled:opacity-60"
            >
              <span
                className={`min-w-0 flex-1 truncate ${value ? 'text-text-default' : 'text-text-muted'}`}
              >
                {triggerLabel}
              </span>
              {saving ? (
                <>
                  <span className="sr-only">Saving</span>
                  <Spinner className="shrink-0 text-text-muted" />
                </>
              ) : (
                <ChevronDown
                  aria-hidden="true"
                  className={`h-icon-row w-icon-row shrink-0 text-text-muted transition-transform ${open ? 'rotate-180' : ''}`}
                />
              )}
            </button>
          </PopoverTrigger>
        </TooltipTrigger>
        {value && !open && (
          <TooltipContent side="top">
            {knowledgeCopy.ingest.modelTriggerTip(value.model, currentProviderLabel)}
          </TooltipContent>
        )}
      </Tooltip>

      <PopoverContent
        align="start"
        sideOffset={6}
        className="w-64 p-0"
        onOpenAutoFocus={(event) => event.preventDefault()}
      >
        <Command
          label="Knowledge models"
          query={query}
          onQueryChange={setQuery}
          className="max-h-[400px]"
        >
          <CommandInput placeholder="Search models" aria-label="Search models" autoFocus />
          <CommandList aria-label="Knowledge models">
            {sections === null ? (
              <Spinner />
            ) : !hasModels ? (
              <NoModelsAvailable />
            ) : visibleRows.length === 0 ? (
              <CommandEmpty>
                <p className="text-body text-text-muted">No models match</p>
                <p className="mt-1 text-supporting text-text-muted">
                  Try a different name or provider.
                </p>
              </CommandEmpty>
            ) : (
              sections.map((section) =>
                section.providers.map((provider) => {
                  const models = (section.modelsByProvider[provider.name] ?? []).filter((model) =>
                    matches(provider, model)
                  );
                  if (models.length === 0) return null;
                  return (
                    // ⚠ The heading comes from `providerOrdering.ts` and must keep
                    // coming from there. This is a third model-selection surface
                    // the design's §14.2 table never lists, and for a long time it
                    // was the ONLY consumer of the group's label field — the
                    // settings grid printed its own literals. Inline the words
                    // here and this picker will quietly go on using the old
                    // taxonomy after every other screen has been relabelled.
                    <CommandGroup
                      key={`${section.key}:${provider.name}`}
                      heading={providerDisplayNames[provider.name] ?? provider.name}
                    >
                      {models.map((model) => {
                        const selected = value?.provider === provider.name && value.model === model;
                        return (
                          <CommandItem
                            key={`${provider.name}:${model}`}
                            selected={selected}
                            onSelect={() => {
                              onChange({ provider: provider.name, model });
                              setOpen(false);
                            }}
                          >
                            <span className="flex min-w-0 flex-1 flex-col">
                              <span className="truncate">{modelDisplayName(model)}</span>
                              {modelDisplayName(model) !== model && (
                                <span className="truncate font-mono text-code text-text-muted">
                                  {model}
                                </span>
                              )}
                            </span>
                            {selected && (
                              <Check
                                className="h-icon-row w-icon-row shrink-0 text-text-default"
                                aria-hidden="true"
                              />
                            )}
                          </CommandItem>
                        );
                      })}
                    </CommandGroup>
                  );
                })
              )
            )}
          </CommandList>
          {hasModels && (
            // One line and its InfoTip (spec 3.12). The "Set as default" chip that
            // sat here looked like a button and did nothing: picking a row IS
            // setting the base's default.
            <div className="flex flex-none items-center gap-1 border-t border-border-subtle px-3 py-2 text-supporting text-text-muted">
              <span>{knowledgeCopy.ingest.modelUse}</span>
              <InfoTip
                label={knowledgeCopy.ingest.modelUseLabel}
                help={knowledgeCopy.ingest.modelUseInfo}
              />
            </div>
          )}
        </Command>
      </PopoverContent>
    </Popover>
  );
}
