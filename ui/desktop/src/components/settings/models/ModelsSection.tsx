import { View } from '../../../utils/navigationUtils';
import ResetProviderSection from '../reset_provider/ResetProviderSection';
import { Button } from '../../ui/button';
import { SettingRow, SettingSection } from '../../ui/setting-row';
import { SETTINGS_SECTION_IDS } from '../settingsSections';
import { modelsDangerCopy, modelsPageLinkCopy } from './copy';

interface ModelsSectionProps {
  setView: (view: View) => void;
}

/**
 * Settings' Models tab after the Models page (models page design PR 2, decision 3). The default
 * model rows, local models and speech models moved to `/models` (`components/models/`), and a
 * link to one of them by its old key is redirected there (`modelsPageRedirect`). What stays:
 *
 * - one row, "Models now have their own page", whose **Open Models** opens the page;
 * - the danger zone (Reset provider and model), whose `critical` button stays where
 *   `redIsRare.test.ts` expects it.
 */
export default function ModelsSection({ setView }: ModelsSectionProps) {
  return (
    <section id="models" className="pb-8">
      <SettingSection title={modelsPageLinkCopy.section} data-testid="settings-models-link">
        <SettingRow
          label={modelsPageLinkCopy.row}
          data-setting-exempt="opens the Models page, where its settings are"
        >
          <Button
            variant="secondary"
            size="sm"
            aria-label={modelsPageLinkCopy.openName}
            onClick={() => setView('models')}
            data-testid="settings-open-models"
          >
            {modelsPageLinkCopy.open}
          </Button>
        </SettingRow>
      </SettingSection>

      <SettingSection id={SETTINGS_SECTION_IDS.modelsDangerZone} title={modelsDangerCopy.section}>
        <ResetProviderSection setView={setView} />
      </SettingSection>
    </section>
  );
}
