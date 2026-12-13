import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { ProviderDetails } from '../../api';
import { useConfig } from '../ConfigContext';
import { PAGE_MOUNT_PROVIDER_CATALOG } from '../../utils/providerCatalogRead';
import { SettingSection } from '../ui/setting-row';
import { Disclosure } from '../ui/disclosure';
import ProviderCatalog, { type ProviderRowDecoration } from '../settings/providers/ProviderCatalog';
import LocalModelInventory from '../settings/models/LocalModelInventory';
import { llamaServerStore, useLlamaServer } from '../settings/models/llamaServerStore';
import { isInstalled } from '../settings/models/localModelFacts';
import { MODELS_PAGE_SECTIONS } from '../settings/settingsSections';
import type { View } from '../../utils/navigationUtils';
import { chatModelsCopy } from './copy';

export interface ChatModelsSectionProps {
  setView: (view: View) => void;
  /** A provider row's chip, Check and address, from the page's status rows. */
  decorateRow: (provider: ProviderDetails) => ProviderRowDecoration | null;
  /** A provider's settings were saved here: the page starts a check job for it. */
  onProviderSaved: (providerName: string) => void;
  /** The band's "Add custom provider…" bumps this. */
  addCustomProviderRequest: number;
  /**
   * A deep link to the local models section of Settings' old Models tab (`?section=localModels`): open
   * on the Local tab with the Downloaded models disclosure open, so the link lands on it.
   */
  openDownloaded?: boolean;
}

/**
 * The Models page's **Chat models** section: the provider catalog in `page` mode, with its Local ·
 * Institutional · Public tabs, the Llama Server and Ollama cards and the AI agents group, each row
 * decorated with its status chip, its Check and the address its key goes to. The downloaded local
 * files (`LocalModelInventory`, moved from Settings' Models tab) sit behind a **Downloaded models
 * (n)** disclosure at the end of the Local tab. The tab order and the selected-tab rule stay as
 * `docs/desktop-ui/provider-catalog.md` records them.
 */
export default function ChatModelsSection({
  setView,
  decorateRow,
  onProviderSaved,
  addCustomProviderRequest,
  openDownloaded = false,
}: ChatModelsSectionProps) {
  const { getProviders, providersList, read } = useConfig();
  const [loading, setLoading] = useState(providersList.length === 0);
  // `undefined` until read: the catalog holds its opening tab until it knows (`holdUntilSettled`).
  const [configuredProvider, setConfiguredProvider] = useState<string | null | undefined>(
    undefined
  );
  const initialLoadDone = useRef(!loading);
  const [downloadedOpen, setDownloadedOpen] = useState(openDownloaded);
  useEffect(() => {
    if (openDownloaded) setDownloadedOpen(true);
  }, [openDownloaded]);

  // The provider page's reading, kept: a warm list paints at once while a fresh one is fetched.
  useEffect(() => {
    void getProviders(initialLoadDone.current ? PAGE_MOUNT_PROVIDER_CATALOG : false)
      .catch((error: unknown) => console.error('Failed to load providers:', error))
      .finally(() => {
        initialLoadDone.current = true;
        setLoading(false);
      });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Which provider is bound now, read once to pick the opening tab (`defaultCatalogTab`).
  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const value = ((await read('BIOROUTER_PROVIDER', false)) as string) || '';
        if (!cancelled) setConfiguredProvider(value.trim() || null);
      } catch {
        if (!cancelled) setConfiguredProvider(null);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [read]);

  const refreshProviders = useCallback(async () => {
    if (!initialLoadDone.current) return;
    return getProviders(true);
  }, [getProviders]);

  // The disclosure's count reads the shared Llama Server store, which the inventory fills once it
  // is open. Read it once here, so the closed disclosure can say how many are downloaded.
  const { status: llamaStatus } = useLlamaServer();
  useEffect(() => {
    if (llamaServerStore.getSnapshot().status !== null) return;
    void llamaServerStore.refresh().catch(() => {
      // The count is a hint: without the answer the label reads 0 and the inventory says why.
    });
  }, []);
  const downloaded = useMemo(
    () => (llamaStatus?.catalog ?? []).filter(isInstalled).length,
    [llamaStatus]
  );

  const localFooter = (
    <div className="br-models-downloaded" data-testid="models-downloaded">
      <Disclosure
        label={chatModelsCopy.downloaded(downloaded)}
        open={downloadedOpen}
        onOpenChange={setDownloadedOpen}
      >
        <LocalModelInventory />
      </Disclosure>
    </div>
  );

  return (
    <SettingSection
      id={MODELS_PAGE_SECTIONS.chatModels}
      title={chatModelsCopy.section}
      help={chatModelsCopy.help}
      data-testid="models-chat-models"
      data-setting-id="elsewhere.providers"
    >
      <ProviderCatalog
        providers={providersList}
        loading={loading && providersList.length === 0}
        holdUntilSettled
        mode="page"
        refreshProviders={refreshProviders}
        setView={setView}
        configuredProvider={configuredProvider}
        initialTab={openDownloaded ? 'local' : null}
        decorateRow={decorateRow}
        onProviderSaved={onProviderSaved}
        localFooter={localFooter}
        addCustomProviderRequest={addCustomProviderRequest}
        accountMenu
      />
    </SettingSection>
  );
}
