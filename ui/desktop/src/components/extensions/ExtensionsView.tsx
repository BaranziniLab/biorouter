import { View, ViewOptions } from '../../utils/navigationUtils';
import {
  installedBundleFolder,
  useManagedExtensions,
} from '../settings/extensions/ExtensionsSection';
import { ExtensionConfig } from '../../api';
import { MainPanelLayout } from '../Layout/MainPanelLayout';
import { useCallback, useEffect, useRef, useState } from 'react';
import kebabCase from 'lodash/kebabCase';
import ExtensionModal from '../settings/extensions/modal/ExtensionModal';
import {
  getDefaultFormData,
  ExtensionFormData,
  createExtensionConfig,
} from '../settings/extensions/utils';
import { activateExtensionDefault } from '../settings/extensions';
import { ExtensionWriteRefused } from '../settings/extensions/extensionWriteRefusal';
import { useConfig } from '../ConfigContext';
import { BrxtInstallModal } from '../BrxtInstallModal';
import type { RegistryExtension } from '../baam/registry';
import { useMarketplaceInstaller } from '../baam/BrowseExtensionsModal';
import { LibraryPage, useLibraryRegistry } from '../library';
import { Skeleton } from '../ui/skeleton';
import { CapabilityDefault } from '../settings/capabilities/CapabilitiesSection';
import { extensionLibrary, extensionItemId, matchingExtensions } from './extensionLibrary';
import { useExtensionUpdates } from './useExtensionUpdates';
import { sameExtension } from '../../utils/extensionRenames';
import { ExtensionLoadFailureNotice } from './ExtensionLoadFailureNotice';
import { ExtensionConfigWarnings } from './ExtensionConfigWarnings';
import { highlightRow } from './highlightRow';
import { prefersReducedMotion } from '../../styles/motion';
import { EXTENSIONS_COPY } from './copy';
import { startNewSession } from '../../sessions';
import { getInitialWorkingDir } from '../../utils/workingDir';
import { toastError } from '../../toasts';
import { startChatFailureNotice } from '../../utils/startChatFailure';

export type ExtensionsViewOptions = {
  deepLinkConfig?: ExtensionConfig;
  showEnvVars?: boolean;
  brxtFilePath?: string;
};

/** The longest the list waits for that read: an update installing in the background holds it. */
const INVENTORY_WAIT_MS = 500;

export function getExtensionScrollBehavior(): 'auto' | 'smooth' {
  return prefersReducedMotion() ? 'auto' : 'smooth';
}

export default function ExtensionsView({
  setView,
  viewOptions,
}: {
  onClose: () => void;
  setView: (view: View, viewOptions?: ViewOptions) => void;
  viewOptions: ExtensionsViewOptions;
}) {
  const [isAddModalOpen, setIsAddModalOpen] = useState(false);
  const [isBrxtModalOpen, setIsBrxtModalOpen] = useState(false);
  const [brxtPreloadedPath, setBrxtPreloadedPath] = useState<string>();
  const [openRequest, setOpenRequest] = useState<{ id: string }>();
  const [revealName, setRevealName] = useState<string>();
  const scrollTimerRef = useRef<number | null>(null);
  const cancelHighlightRef = useRef<(() => void) | null>(null);
  const { addExtension, getExtensions } = useConfig();
  const { load, loading, refresh } = useLibraryRegistry();
  const updates = useExtensionUpdates();
  // Which rows are installed bundles is known once the configuration and the first read land;
  // drawing before them would move every bundle from Personal to Local.
  const [waited, setWaited] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setWaited(true), INVENTORY_WAIT_MS);
    return () => clearTimeout(timer);
  }, []);
  const management = useManagedExtensions({
    deepLinkConfig: viewOptions.deepLinkConfig,
    showEnvVars: viewOptions.showEnvVars,
    onModalClose: setRevealName,
    catalog: load,
  });
  const reading = !waited && !(updates.ready && management.extensions.length);
  const registry = load?.registry ?? null;
  const [installed, setInstalled] = useState<ReadonlyMap<string, string>>(new Map());
  const [justInstalled, setJustInstalled] = useState<RegistryExtension>();
  const { install, installer } = useMarketplaceInstaller(
    registry,
    management.credits,
    (entry) => {
      setJustInstalled(entry);
      void updates.refresh();
    },
    (entry) => setOpenRequest({ id: 'market:' + entry.id })
  );

  // The installer confirms enrollment and reloads config before reporting success.
  // Keep the join only for this visit, including on hosts without desktop inventory.
  useEffect(() => {
    if (!justInstalled) return;
    const matches = matchingExtensions(management.extensions, justInstalled);
    if (matches.length === 1) {
      const folder = installedBundleFolder(matches[0]);
      if (folder) setInstalled((prev) => new Map(prev).set(folder, justInstalled.id));
      setOpenRequest({ id: extensionItemId(matches[0]) });
    }
    setJustInstalled(undefined);
  }, [justInstalled, management.extensions]);

  useEffect(() => {
    const folders = new Set(management.extensions.map(installedBundleFolder));
    setInstalled((previous) => {
      if (!previous.size || [...previous.keys()].every((name) => folders.has(name)))
        return previous;
      return new Map([...previous].filter(([name]) => folders.has(name)));
    });
  }, [management.extensions]);
  const { items, updateKeys } = extensionLibrary(management, updates, registry, install, installed);

  useEffect(() => {
    if (viewOptions.deepLinkConfig && !viewOptions.showEnvVars) {
      setRevealName(viewOptions.deepLinkConfig.name);
    }
  }, [viewOptions.deepLinkConfig, viewOptions.showEnvVars]);

  const reveal =
    revealName &&
    (management.extensions.find((ext) => ext.name === revealName) ??
      management.extensions.find((ext) => sameExtension(ext.name, revealName)));

  const scrollToExtension = useCallback((extensionName: string) => {
    if (scrollTimerRef.current !== null) window.clearTimeout(scrollTimerRef.current);
    cancelHighlightRef.current?.();
    cancelHighlightRef.current = null;

    scrollTimerRef.current = window.setTimeout(() => {
      scrollTimerRef.current = null;
      const element = document.getElementById(`extension-${kebabCase(extensionName)}`);
      if (element) {
        element.scrollIntoView({
          behavior: getExtensionScrollBehavior(),
          block: 'center',
        });
        // The wash `main.css` owns (`.br-highlight`), not an inline ring.
        cancelHighlightRef.current = highlightRow(element);
      }
    }, 200);
  }, []);

  useEffect(() => {
    return () => {
      if (scrollTimerRef.current !== null) window.clearTimeout(scrollTimerRef.current);
      cancelHighlightRef.current?.();
    };
  }, []);

  useEffect(() => {
    if (reveal) {
      scrollToExtension(reveal.name);
      setRevealName(undefined);
    }
  }, [reveal, scrollToExtension]);

  // Open BrxtInstallModal automatically when a file path is pre-loaded via IPC
  useEffect(() => {
    if (viewOptions.brxtFilePath) {
      setBrxtPreloadedPath(viewOptions.brxtFilePath);
      setIsBrxtModalOpen(true);
    }
  }, [viewOptions.brxtFilePath]);

  const handleModalClose = () => {
    setIsAddModalOpen(false);
  };

  /**
   * The dialog stays open while the daemon is asked, and closes itself when this resolves. A
   * refusal the person can act on (a name Biorouter keeps for one of its own capabilities) is
   * rethrown, so the dialog shows the sentence and keeps what was typed; any other failure has
   * raised its toast in `activateExtensionDefault`, and the dialog closes as it always did.
   */
  const handleAddExtension = async (formData: ExtensionFormData) => {
    const extensionConfig = createExtensionConfig(formData);

    try {
      await activateExtensionDefault({
        addToConfig: addExtension,
        extensionConfig: extensionConfig,
      });
    } catch (error) {
      if (error instanceof ExtensionWriteRefused) throw error;
      console.error('Failed to activate extension:', error);
    }
    await getExtensions(true).catch(() =>
      toastError({
        title: 'Could not refresh extensions',
        msg: 'Try refreshing the marketplace again.',
      })
    );
  };

  return (
    <MainPanelLayout removeTopPadding>
      <LibraryPage
        kind="extension"
        items={items}
        info={EXTENSIONS_COPY.info}
        moreLabel="More extension actions"
        filterLabel={EXTENSIONS_COPY.filterLabel}
        registry={load}
        marketLoading={loading}
        loading={reading}
        loadingContent={
          <div className="flex flex-col gap-2" role="status" aria-label="Loading extensions">
            <Skeleton className="h-[60px] w-full" />
            <Skeleton className="h-[60px] w-full" />
          </div>
        }
        headerActions={<CapabilityDefault capability="extensionmanager" />}
        onCreate={() => setIsAddModalOpen(true)}
        addActions={[
          {
            label: EXTENSIONS_COPY.fromFile,
            action: 'install-source',
            onSelect: () => setIsBrxtModalOpen(true),
          },
          {
            label: EXTENSIONS_COPY.custom,
            action: 'new',
            onSelect: () => setIsAddModalOpen(true),
          },
        ]}
        pageActions={
          window.electron?.checkExtensionUpdates
            ? [
                {
                  label: 'Check for updates',
                  action: 'check-updates',
                  disabled: updates.busy,
                  onSelect: () => void updates.run(),
                },
              ]
            : []
        }
        updateAll={
          updateKeys.length
            ? {
                label: updateKeys.length === 1 ? 'Update 1' : 'Update all ' + updateKeys.length,
                action: null,
                disabled: updates.busy,
                onSelect: () => updates.run(updateKeys),
              }
            : undefined
        }
        onRefresh={() => {
          refresh();
          void updates.refresh();
        }}
        revealId={reveal ? extensionItemId(reveal) : undefined}
        openRequest={openRequest}
        notices={
          <>
            {updates.status && (
              <p role="status" className="text-supporting text-text-muted">
                {updates.status}
              </p>
            )}
            <ExtensionLoadFailureNotice
              onAskBiorouter={(hints) =>
                // The eighth surface that starts a chat, and it reports a failed
                // start in the same words as the other seven — the census in
                // `utils/startChatFailure.test.ts` is what says so. Without this
                // the rejection was unhandled: the notice stayed on screen and
                // nothing said the chat had not opened.
                void startNewSession(getInitialWorkingDir(), hints, setView).catch((error) =>
                  toastError(startChatFailureNotice(error, { kept: false }))
                )
              }
            />
            <ExtensionConfigWarnings />
          </>
        }
      />
      {management.dialogs}
      {installer}
      {/* Modal for adding a new extension */}
      {isAddModalOpen && (
        <ExtensionModal
          title={EXTENSIONS_COPY.customTitle}
          initialData={getDefaultFormData()}
          onClose={handleModalClose}
          onSubmit={handleAddExtension}
          submitLabel={EXTENSIONS_COPY.customSubmit}
          modalType={'add'}
        />
      )}
      {isBrxtModalOpen && (
        <BrxtInstallModal
          onClose={() => {
            setIsBrxtModalOpen(false);
            setBrxtPreloadedPath(undefined);
          }}
          onInstalled={() => {
            void updates.refresh();
          }}
          preloadedFilePath={brxtPreloadedPath}
        />
      )}
    </MainPanelLayout>
  );
}
