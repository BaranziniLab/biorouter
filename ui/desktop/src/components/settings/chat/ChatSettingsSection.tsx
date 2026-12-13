import CapabilityPageLinks from '../CapabilityPageLinks';
import { ContextsSection } from '../contexts/ContextsSection';
import { AutoCompactionRow } from './AutoCompactionRow';
import { CapabilitiesSection } from '../capabilities/CapabilitiesSection';
import { BrsdkSection } from '../brsdk/BrsdkSection';
import MemorySection from '../memory/MemorySection';
import { SettingSection } from '../../ui/setting-row';
import { SETTINGS_SECTION_IDS } from '../settingsSections';
import { chatSectionsCopy } from './copy';

export default function ChatSettingsSection() {
  return (
    <>
      <SettingSection
        id={SETTINGS_SECTION_IDS.capabilities}
        title="New chats start with"
        help={chatSectionsCopy.capabilitiesHelp}
      >
        <CapabilitiesSection />
        <CapabilityPageLinks />
      </SettingSection>
      <MemorySection />
      <SettingSection
        id={SETTINGS_SECTION_IDS.contexts}
        title={chatSectionsCopy.contexts}
        help={chatSectionsCopy.contextsHelp}
      >
        <ContextsSection />
        <AutoCompactionRow />
      </SettingSection>

      <SettingSection
        id={SETTINGS_SECTION_IDS.appSdk}
        title={chatSectionsCopy.appSdk}
        help={chatSectionsCopy.appSdkHelp}
      >
        <BrsdkSection />
      </SettingSection>
    </>
  );
}
