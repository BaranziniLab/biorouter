import { useState, type ReactNode } from 'react';
import { Button } from '../../../ui/button';
import { SettingRow } from '../../../ui/setting-row';
import { CrewTaskModelRow } from './CrewTaskModelRow';
import { DefaultWorkerModelRow } from './DefaultWorkerModelRow';
import { SwitchModelModal } from './SwitchModelModal';
import type { View } from '../../../../utils/navigationUtils';
import { HostManagedModelNote } from '../../../privacy/HostManagedModelNote';
import { HOST_MANAGED_MODEL_REASON } from '../../../privacy/hostManagedModelCopy';
import { useProvidersAreHostManaged } from '../../../../utils/providerSetupAccess';
import { defaultModelCopy } from '../copy';

interface ConfigureModelButtonsProps {
  setView: (view: View) => void;
  /** The model and provider in force, shown as the Model row's value. */
  modelValue?: ReactNode;
}

/**
 * The Models page's "In use" rows: the model new chats start on with a `Change…` action, the
 * model subagents run on when the agent names none (`DefaultWorkerModelRow`), and the model Crew
 * tasks start on (`CrewTaskModelRow`, Crew design OW-11). They moved here from Settings' Models tab
 * (models page design PR 2) unchanged. The `Providers` row with `Manage…` did not move: the page's
 * Chat models section is the provider catalog itself.
 *
 * The visible word is short ("Change…"); the accessible name stays the longer one the daemon's
 * docs and the tests use ("Switch models"). It is set as `aria-label`, which `SettingRow` leaves
 * alone, so the row label never replaces it.
 */
export default function ModelSettingsButtons({ setView, modelValue }: ConfigureModelButtonsProps) {
  const [isAddModelModalOpen, setIsAddModelModalOpen] = useState(false);
  // SD-1: the dialog this opens ends in `/config/set_provider`, which a
  // browser-served daemon refuses unless it admitted this page (SD-18). The
  // provider catalog below it on the page stays live: storing an API key is not
  // a capability write.
  const hostManaged = useProvidersAreHostManaged();

  return (
    <>
      <SettingRow
        data-setting-id="elsewhere.default_model"
        label={defaultModelCopy.model}
        value={modelValue}
      >
        <Button
          variant="secondary"
          size="sm"
          aria-label={defaultModelCopy.changeName}
          disabled={hostManaged}
          title={hostManaged ? HOST_MANAGED_MODEL_REASON : undefined}
          onClick={hostManaged ? undefined : () => setIsAddModelModalOpen(true)}
        >
          {defaultModelCopy.change}
        </Button>
      </SettingRow>
      {isAddModelModalOpen ? (
        <SwitchModelModal
          sessionId={null}
          setView={setView}
          onClose={() => setIsAddModelModalOpen(false)}
        />
      ) : null}
      <DefaultWorkerModelRow />
      <CrewTaskModelRow />
      <HostManagedModelNote className="mt-3" />
    </>
  );
}
