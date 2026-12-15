import {
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
  type RefObject,
} from 'react';
import type { ProviderTier } from '../../../api/types.gen';
import type { EmbeddedBrowserDownload, EmbeddedBrowserState } from '../../../browser/types';
import {
  isRunningState,
  useChatStreamRegistry,
  type ChatStreamSnapshot,
} from '../../../hooks/chatStreamStore';
import { toastError } from '../../../toasts';
import { openInBrowser, previewOpenTarget } from '../../../utils/openInBrowser';
import { stopBrowser } from '../../browser/browserApi';
import { ChromeImportOffer } from '../../browser/chromeImport/ChromeImportOffer';
import { useConfig } from '../../ConfigContext';
import { ChevronDown, ChevronUp, X } from '../../icons/app-icons';
import { useModelAndProvider } from '../../ModelAndProviderContext';
import { chatBinding } from '../../privacy/pinnedModel';
import { readResolvedProviderTier } from '../../privacy/useBoundProviderTier';
import { usePrivacyBasis } from '../../privacy/usePrivacyBasis';
import { useHeldChatModel } from '../../settings/models/pendingChatModel';
import { Button } from '../../ui/button';
import { InfoTip } from '../../ui/info-tip';
import { Tooltip, TooltipContent, TooltipTrigger } from '../../ui/Tooltip';
import { useCountFigures } from '../AnnotationOverlay';
import { hostTitle } from '../artifactIdentity';
import { PREVIEW_COPY } from '../copy';
import { panelStore } from '../panel/panelStore';
import type { PanelKey, PanelTab } from '../panel/panelTypes';
import { pageHost } from './pageHost';
import './web.css';

/** What the rows above a page say. Kept here: `copy.ts` is the panel shell's. */
export const PAGE_NOTICE_COPY = {
  agentWorking: 'The agent is using this page',
  stop: 'Stop',
  stopFailed: 'Could not stop the agent',
  tryAgain: 'Try again.',
  find: 'Find in page',
  previousMatch: 'Previous match',
  nextMatch: 'Next match',
  closeFind: 'Close find',
  matches: (active: number, total: number) =>
    total === 0 ? 'No matches' : `${active} of ${total}`,
  dismiss: 'Dismiss',
  openInDefaultBrowser: 'Open in default browser',
  ask: (site: string) =>
    site.startsWith('app:')
      ? 'Let the agent read this application?'
      : `Let the agent read ${site}?`,
  /** The icon button reads "About what the agent reads". */
  askHelpLabel: 'what the agent reads',
  askHelp: (site: string, provider: string) =>
    site.startsWith('app:')
      ? `What this application shows goes to ${provider} and stays in this chat. You are asked once for each application in this chat, and again if the chat moves to a model of another provider.`
      : `The pages of this site as you see them, also where you are signed in, go to ${provider} and stay in this chat. You are asked once for each site in this chat, and again if the chat moves to a model of another provider.`,
  allow: 'Allow',
  hide: 'Hide',
  download: (download: EmbeddedBrowserDownload) => {
    if (download.state === 'completed') return `Downloaded ${download.filename}`;
    if (download.state === 'cancelled') return `Download of ${download.filename} cancelled`;
    if (download.state === 'interrupted') return `Download of ${download.filename} failed`;
    if (download.totalBytes > 0) {
      const part = Math.min(1, download.receivedBytes / download.totalBytes);
      return `Downloading ${download.filename}, ${Math.floor(part * 100)}%`;
    }
    return `Downloading ${download.filename}…`;
  },
} as const;

export interface PageNoticesProps {
  panelKey: PanelKey;
  tab: PanelTab;
  viewId: string;
  /** The address the tab was opened for. */
  url: string;
  state: EmbeddedBrowserState | null;
  /** An agent operation is running in the page. */
  working: boolean;
  /** `pageHost.findRequest`: 0 while the find row is closed. */
  findRequest: number;
  sessionId?: string;
  /** False where the agent sees no panel (a sub-agent's chat, a saved chat): no site is asked for. */
  agentSeesPanel: boolean;
  /** Chrome's logins and bookmarks are offered, once, on a website the person opened. */
  offerImport: boolean;
  onImport(): void;
  onOfferAnswered(): void;
}

/**
 * The row above a page (panel.md 8.5). One at a time, in this order: the agent is using the page;
 * find; what the page did (an error, a note, a download, the Chrome offer); the line that asks for
 * a site. None of them takes the keyboard, except find, which the person opened.
 */
export function PageNotices(props: PageNoticesProps): ReactNode {
  const { tab, viewId, url, state, working, findRequest, sessionId } = props;
  const browser = window.electron?.embeddedBrowser;
  // Kept while the agent's row stands in for the find row.
  const [findText, setFindText] = useState('');
  const focusedRequest = useRef(0);

  if (working) return <AgentRow sessionId={sessionId} />;
  if (findRequest > 0) {
    return (
      <FindRow
        viewId={viewId}
        request={findRequest}
        focusedRequest={focusedRequest}
        text={findText}
        onText={setFindText}
        state={state}
      />
    );
  }

  if (state?.error) {
    return (
      <Row testId="embedded-browser-error" text={state.error}>
        {state.errorOffersExternal && (
          <RowButton onClick={() => void openInBrowser(previewOpenTarget(url, state))}>
            {PAGE_NOTICE_COPY.openInDefaultBrowser}
          </RowButton>
        )}
      </Row>
    );
  }

  const notice = state?.notice;
  if (notice) {
    const act = () => {
      const { action } = notice;
      if (!action) return;
      // The page goes where its note says, and the note goes with the page it was about.
      if (action.kind === 'open-here') {
        void browser?.navigate(viewId, action.url);
        return;
      }
      if (action.kind === 'open-tab') {
        panelStore.openPlace(
          props.panelKey,
          { kind: 'web', url: action.url, origin: 'person' },
          hostTitle(action.url),
          { newTab: true, hidden: tab.hidden }
        );
      } else {
        void openInBrowser(action.url);
      }
      void browser?.dismissNotice?.(viewId);
    };
    return (
      <Row
        testId="embedded-browser-notice"
        text={notice.text}
        onDismiss={() => void browser?.dismissNotice?.(viewId)}
      >
        {notice.action && <RowButton onClick={act}>{notice.action.label}</RowButton>}
      </Row>
    );
  }

  const download = state?.download;
  if (download) {
    const running = download.state === 'progressing';
    return (
      <Row
        testId="embedded-browser-download"
        text={PAGE_NOTICE_COPY.download(download)}
        onDismiss={running ? undefined : () => void browser?.dismissNotice?.(viewId)}
      >
        {download.state === 'completed' && (
          <RowButton onClick={() => void browser?.showDownload?.(viewId)}>
            {window.electron?.platform === 'darwin'
              ? PREVIEW_COPY.revealInFinder
              : PREVIEW_COPY.showInFolder}
          </RowButton>
        )}
      </Row>
    );
  }

  if (props.offerImport) {
    return <ChromeImportOffer onImport={props.onImport} onNotNow={props.onOfferAnswered} />;
  }

  // The answer is main's; these are only the cases where there is nothing to ask.
  const site = state?.site;
  if (
    !props.agentSeesPanel ||
    !site ||
    state.answer !== null ||
    state.local ||
    tab.hidden ||
    tab.openedBy === 'agent'
  ) {
    return null;
  }
  return (
    <SiteRow
      key={site}
      panelKey={props.panelKey}
      tabId={tab.id}
      viewId={viewId}
      site={site}
      sessionId={sessionId}
    />
  );
}

// ── The rows ────────────────────────────────────────────────────────────────

function Row({
  testId,
  text,
  help,
  live = 'polite',
  children,
  onDismiss,
}: {
  testId: string;
  text: string;
  help?: ReactNode;
  live?: 'polite' | 'off';
  children?: ReactNode;
  onDismiss?: () => void;
}) {
  return (
    <div className="br-page-row" data-testid={testId}>
      <div className="br-page-row__say">
        <p className="br-page-row__text" role="status" aria-live={live}>
          {text}
        </p>
        {help}
      </div>
      <div className="br-page-row__actions">
        {children}
        {onDismiss && (
          <RowIcon label={PAGE_NOTICE_COPY.dismiss} onClick={onDismiss}>
            <X className="h-3.5 w-3.5" aria-hidden="true" />
          </RowIcon>
        )}
      </div>
    </div>
  );
}

function RowButton({ onClick, children }: { onClick: () => void; children: ReactNode }) {
  return (
    <Button type="button" variant="ghost" size="xs" onClick={onClick}>
      {children}
    </Button>
  );
}

/** Its name opens upward: below it the page would hide it. */
function RowIcon({
  label,
  onClick,
  disabled,
  children,
}: {
  label: string;
  onClick: () => void;
  disabled?: boolean;
  children: ReactNode;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          shape="round"
          size="xs"
          aria-label={label}
          disabled={disabled}
          onClick={onClick}
        >
          {children}
        </Button>
      </TooltipTrigger>
      <TooltipContent side="top">{label}</TooltipContent>
    </Tooltip>
  );
}

function AgentRow({ sessionId }: { sessionId?: string }) {
  const [stopping, setStopping] = useState(false);
  const stop = () => {
    if (!sessionId) return;
    setStopping(true);
    stopBrowser(sessionId)
      .catch(() =>
        toastError({ title: PAGE_NOTICE_COPY.stopFailed, msg: PAGE_NOTICE_COPY.tryAgain })
      )
      .finally(() => setStopping(false));
  };
  return (
    <Row testId="page-agent-working" text={PAGE_NOTICE_COPY.agentWorking}>
      {sessionId && (
        <Button type="button" variant="ghost" size="xs" disabled={stopping} onClick={stop}>
          {PAGE_NOTICE_COPY.stop}
        </Button>
      )}
    </Row>
  );
}

function FindRow({
  viewId,
  request,
  focusedRequest,
  text,
  onText,
  state,
}: {
  viewId: string;
  request: number;
  /** The last request that put the keyboard in the field. */
  focusedRequest: RefObject<number>;
  text: string;
  onText(text: string): void;
  state: EmbeddedBrowserState | null;
}) {
  const fieldRef = useRef<HTMLInputElement | null>(null);
  const countFigures = useCountFigures();
  const browser = window.electron?.embeddedBrowser;

  // The person asked for it: into the field, with its text selected. Once for each time they ask.
  useEffect(() => {
    if (focusedRequest.current === request) return;
    focusedRequest.current = request;
    fieldRef.current?.focus();
    fieldRef.current?.select();
  }, [focusedRequest, request]);

  const find = (value: string, findNext: boolean, forward = true) =>
    void browser?.find?.(viewId, value, { forward, findNext });
  const matches = text ? state?.find : null;

  return (
    <div className="br-page-row" data-testid="page-find">
      <label className="br-page-row__find">
        <input
          ref={fieldRef}
          aria-label={PAGE_NOTICE_COPY.find}
          placeholder={PAGE_NOTICE_COPY.find}
          value={text}
          spellCheck={false}
          autoComplete="off"
          onChange={(event) => {
            onText(event.target.value);
            find(event.target.value, false);
          }}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return;
            if (event.key === 'Escape') {
              event.preventDefault();
              event.stopPropagation();
              pageHost.closeFind(viewId);
            } else if (event.key === 'Enter' && text) {
              event.preventDefault();
              find(text, true, !event.shiftKey);
            }
          }}
        />
      </label>
      <span className="br-page-row__count" style={countFigures} aria-live="polite">
        {matches ? PAGE_NOTICE_COPY.matches(matches.activeMatchOrdinal, matches.matches) : ''}
      </span>
      <div className="br-page-row__actions">
        <RowIcon
          label={PAGE_NOTICE_COPY.previousMatch}
          disabled={!text}
          onClick={() => find(text, true, false)}
        >
          <ChevronUp className="h-3.5 w-3.5" aria-hidden="true" />
        </RowIcon>
        <RowIcon
          label={PAGE_NOTICE_COPY.nextMatch}
          disabled={!text}
          onClick={() => find(text, true)}
        >
          <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
        </RowIcon>
        <RowIcon label={PAGE_NOTICE_COPY.closeFind} onClick={() => pageHost.closeFind(viewId)}>
          <X className="h-3.5 w-3.5" aria-hidden="true" />
        </RowIcon>
      </div>
    </div>
  );
}

/** The lines a screen reader has already heard in this window: one per chat, provider and site. */
const announced = new Set<string>();

/** Tests only. */
export function resetPageNoticesForTests(): void {
  announced.clear();
}

/**
 * "Let the agent read ucsf.edu?" (context.md 4.2): asked once per site, chat and provider, and only
 * while the chat's model is public. Until the tier is known nothing is asked: main refuses the
 * agent either way. Both answers name the site on the line, so one that comes after the page moved
 * is not recorded for the site it moved to; main draws the line again for that one.
 */
function SiteRow({
  panelKey,
  tabId,
  viewId,
  site,
  sessionId,
}: {
  panelKey: PanelKey;
  tabId: string;
  viewId: string;
  site: string;
  sessionId?: string;
}) {
  const model = useAgentModel(panelKey, sessionId);
  const line = `${panelKey} ${model.provider ?? ''} ${site}`;
  // Back on the tab, or the site met again: the line is drawn and not read out a second time.
  const heard = useMemo(() => announced.has(line), [line]);
  useEffect(() => {
    if (model.isPublic) announced.add(line);
  }, [line, model.isPublic]);

  if (!model.isPublic) return null;
  return (
    <Row
      testId="page-site-ask"
      text={PAGE_NOTICE_COPY.ask(site)}
      live={heard ? 'off' : 'polite'}
      help={
        <InfoTip
          label={PAGE_NOTICE_COPY.askHelpLabel}
          help={PAGE_NOTICE_COPY.askHelp(site, model.name)}
        />
      }
    >
      <RowButton onClick={() => void pageHost.answerSite(viewId, site, 'yes', model.provider)}>
        {PAGE_NOTICE_COPY.allow}
      </RowButton>
      <RowButton
        onClick={() => {
          void pageHost.answerSite(viewId, site, 'no', model.provider);
          panelStore.setHidden(panelKey, tabId, true);
        }}
      >
        {PAGE_NOTICE_COPY.hide}
      </RowButton>
    </Row>
  );
}

/** One fact of a chat this window holds, live. `pick` gives a plain value; `undefined` without one. */
function useChatFact<T extends string | boolean | undefined>(
  sessionId: string | undefined,
  pick: (now: ChatStreamSnapshot) => T
): T | undefined {
  const registry = useChatStreamRegistry();
  const chat = sessionId ? registry.peekController(sessionId) : undefined;
  return useSyncExternalStore(chat?.subscribe ?? noChat, () =>
    chat ? pick(chat.getSnapshot()) : undefined
  );
}

const noChat = () => () => {};

/**
 * The model that would read the page, as the agent's side will have it: this chat's own, which is
 * not the one new chats start on. The chat's row and its last turn name it, then the pick of a chat
 * that is not sent yet, then the model of new chats. A public decision model can make a chat on a
 * private model public; the daemon says so (`privacyBasis`), and nothing here works it out.
 */
export function useAgentModel(
  panelKey: PanelKey,
  sessionId: string | undefined
): { provider: string | null; name: string; isPublic: boolean } {
  const { currentProvider } = useModelAndProvider();
  const { getProviders } = useConfig();
  const bound = useChatFact(
    sessionId,
    (now) => chatBinding(now.session, now.pinnedModel)?.provider
  );
  const [held] = useHeldChatModel(panelKey.startsWith('tab:') ? panelKey.slice(4) : undefined);
  const provider = bound ?? held?.provider ?? currentProvider;

  const [row, setRow] = useState<{ provider: string; name?: string; tier?: ProviderTier }>();
  useEffect(() => {
    if (!provider) return;
    let current = true;
    getProviders(false)
      .then((rows) => {
        const found = rows.find((item) => item.name === provider);
        const name = found?.metadata?.display_name;
        if (current) setRow({ provider, name, tier: readResolvedProviderTier(found) });
      })
      .catch(() => undefined);
    return () => {
      current = false;
    };
  }, [provider, getProviders]);
  // Nothing read for one provider is ever said of another.
  const known = row?.provider === provider ? row : undefined;

  const classified = useChatFact(sessionId, (now) => now.session?.privacy_tier);
  const running = useChatFact(sessionId, (now) => isRunningState(now.chatState));
  // Asked only for a private model in a public chat, and again as a turn starts or ends.
  const basis = usePrivacyBasis(
    known?.tier === 'private' ? sessionId : undefined,
    classified,
    running
  );
  return {
    provider,
    name: known?.name || provider || 'the model’s provider',
    isPublic: known?.tier === 'public' || (known?.tier === 'private' && basis !== null),
  };
}
