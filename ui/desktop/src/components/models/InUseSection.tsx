import { useCallback, useEffect, useRef, useState } from 'react';
import type { View } from '../../utils/navigationUtils';
import ModelSettingsButtons from '../settings/models/subcomponents/ModelSettingsButtons';
import { useConfig } from '../ConfigContext';
import {
  UNKNOWN_PROVIDER_MSG,
  UNKNOWN_PROVIDER_TITLE,
  useModelAndProvider,
} from '../ModelAndProviderContext';
import { toastError } from '../../toasts';
import { Skeleton } from '../ui/skeleton';
import { SettingSection } from '../ui/setting-row';
import { SETTINGS_SECTION_IDS } from '../settings/settingsSections';
import { joinModelValue, knownDefaultModelValue } from '../settings/models/defaultModelValue';
import { modelDisplayName } from '../bottom_menu/modelLabel';
import { inUseCopy } from './copy';

/**
 * The Models page's **In use** section: New chats (the default model), Default worker model and
 * Crew task model, each with its Change…. Moved here from Settings' Models tab (models page design
 * PR 2), with the same reading of the model in force and the same DOM id
 * (`SETTINGS_SECTION_IDS.defaultModel`), so a deep link by its old key still lands on it.
 */
export default function InUseSection({ setView }: { setView: (view: View) => void }) {
  const { read, getProviders, providersList } = useConfig();
  const {
    getCurrentModelDisplayName,
    getCurrentProviderDisplayName,
    currentModel,
    currentProvider,
  } = useModelAndProvider();

  // The New chats row's value. `null` is "not known yet" and is the only state that draws a
  // skeleton: the app already holds the model and provider in force, so a visit starts on the
  // words and the daemon's answer, which says the same, replaces them in place (V4-R7-1).
  const [modelValue, setModelValue] = useState<string | null>(() =>
    knownDefaultModelValue(currentModel, currentProvider, providersList)
  );

  const loadModelData = useCallback(async () => {
    let shownModel = '';
    try {
      // The display name every surface shows (T1 F2). The context answers with a predefined
      // alias or a Llama Server catalog name when the model has one, which `modelDisplayName`
      // leaves as it is (a name is never re-read as an id), else with the id itself.
      shownModel = modelDisplayName(await getCurrentModelDisplayName());

      let providerLabel: string | null;
      const providerDisplayName = await getCurrentProviderDisplayName();
      if (providerDisplayName) {
        providerLabel = providerDisplayName;
      } else {
        const providerName = (await read('BIOROUTER_PROVIDER', false)) as string | null;
        const providers = await getProviders(false);
        const providerDetailsList = providers.filter((provider) => provider.name === providerName);

        if (!providerName) {
          // No provider configured yet (a fresh install, or one reset to empty) is not a broken
          // config, so there is nothing to warn about: the row says "Select Model" and Change…
          // is the way on. The toast is for a config that names a provider nobody knows (#575).
          providerLabel = null;
        } else if (providerDetailsList.length != 1) {
          toastError({
            title: UNKNOWN_PROVIDER_TITLE,
            msg: UNKNOWN_PROVIDER_MSG,
          });
          providerLabel = providerName;
        } else {
          providerLabel = providerDetailsList[0].metadata.display_name;
        }
      }
      // One write once both halves are known, so a row that already shows a value never reads
      // the new model beside the old provider.
      setModelValue(joinModelValue(shownModel, providerLabel));
    } catch (error) {
      console.error('Error loading model data:', error);
      setModelValue((shown) => shown ?? joinModelValue(shownModel, null));
    }
  }, [read, getProviders, getCurrentModelDisplayName, getCurrentProviderDisplayName]);

  useEffect(() => {
    loadModelData();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const prevModelRef = useRef<string | null>(null);
  const prevProviderRef = useRef<string | null>(null);

  useEffect(() => {
    if (
      currentModel &&
      currentProvider &&
      (currentModel !== prevModelRef.current || currentProvider !== prevProviderRef.current)
    ) {
      prevModelRef.current = currentModel;
      prevProviderRef.current = currentProvider;
      // A switch made while the page is open changes the words now, from what the app holds, and
      // when it cannot say, the row waits on a skeleton: the old model beside a new switch would
      // be wrong, and a wrong word is worse than a short wait.
      setModelValue(knownDefaultModelValue(currentModel, currentProvider, providersList));
      loadModelData();
    }
  }, [currentModel, currentProvider, providersList, loadModelData]);

  return (
    <SettingSection
      id={SETTINGS_SECTION_IDS.defaultModel}
      title={inUseCopy.section}
      help={inUseCopy.help}
      data-testid="models-in-use"
    >
      <ModelSettingsButtons
        setView={setView}
        modelValue={modelValue === null ? <Skeleton className="h-4 w-40" /> : modelValue}
      />
    </SettingSection>
  );
}
