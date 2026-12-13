import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { Button } from '../ui/button';
import { InfoTip } from '../ui/info-tip';
import { Note } from '../ui/note';
import { Progress } from '../ui/progress';
import {
  DecisionRequestError,
  fetchDecisionInstall,
  installRunning,
  refusalText,
  startDecisionInstall,
  type DecisionInstallStatus,
  type InstallableDecisionModel,
} from '../../utils/sessionDecisions';
import { openInBrowser } from '../../utils/openInBrowser';
import { isBrowserSurface } from '../../utils/surface';

/** Where to get Ollama, as `utils/ollamaDetection.ts` names it. */
export const OLLAMA_DOWNLOAD_URL = 'https://ollama.com/download';

/** The model named when the daemon offers none (`OLLAMA_DEFAULT_DECISION_MODEL`). */
const DEFAULT_MODEL = 'tev1:0.8b';
const DEFAULT_SIZE = '1.5 GB';

/** `1.5 GB` from the offer's `about 1.5 GB`, so the help says "About" once. */
function bareSize(size: string | null | undefined): string {
  const trimmed = size?.trim().replace(/^about\s+/i, '') ?? '';
  return trimmed || DEFAULT_SIZE;
}

/**
 * The panel's words. `here` is "this computer", or, in a `biorouter serve`
 * browser, "the computer Biorouter runs on": the install runs in the daemon, so
 * the model lands on the daemon's computer, which is not the one in front of the
 * person there.
 */
export const DECISION_INSTALL_COPY = {
  here: 'this computer',
  hereInBrowser: 'the computer Biorouter runs on',
  why: {
    private: (here: string) =>
      `This chat is private, so only a decision model on ${here} may read it, and none is installed.`,
    crew: (here: string) =>
      `This chat works under a Crew grant, so only a decision model on ${here} may read it, and none is installed.`,
    none: 'No decision model is installed and no Baseten key is set.',
  },
  /**
   * What the model is, as the help of the InfoTip after Install (its glyph is named
   * "About {model}"): a download's size, never the only carrier of a consequence.
   */
  about: (size: string, here: string) => `About ${size}, runs in Ollama on ${here}.`,
  install: (model: string) => `Install ${model}`,
  installing: (model: string) => `Installing ${model}`,
  downloading: (model: string) => `Downloading ${model}…`,
  downloaded: (model: string, done: string, total: string) =>
    `Downloading ${model}… ${done} of ${total}`,
  verifying: 'Checking that Ollama answers decisions with it…',
  /** A Llama Server install: the files are hashed and the decision server starts on them. */
  verifyingLocal: (model: string) => `Checking ${model} and starting it…`,
  /** A Clef model on the bundled Llama Server: one button and its InfoTip. */
  download: (model: string) => `Download ${model}`,
  aboutLocal: (size: string, here: string, readsImages: boolean, fit: string | null) =>
    [`About ${size}, runs in Llama Server on ${here}.`, readsImages ? 'Reads images.' : null, fit]
      .filter(Boolean)
      .join(' '),
  installed: (model: string) => `${model} is installed.`,
  retry: 'Retry',
  getOllama: 'Get Ollama',
  checkAgain: 'Check again',
  readFailed: (detail: string | null) =>
    detail
      ? `Could not read whether a decision model can be installed. ${detail}`
      : 'Could not read whether a decision model can be installed.',
};

const copy = DECISION_INSTALL_COPY;

/** Why the chat has no decision model it may use, which picks the panel's first sentence. */
export type DecisionInstallReason = 'private' | 'crew' | 'none';

/** `412 MB`, `1.5 GB`: decimal units, as Ollama and the offer's size say them. */
export function formatInstallBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 MB';
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`;
  if (bytes >= 1e6) return `${Math.round(bytes / 1e6)} MB`;
  return `${Math.max(1, Math.round(bytes / 1e3))} KB`;
}

/** The Ollama model an Install press installs: the daemon's default offer, else the first. */
function defaultOffer(status: DecisionInstallStatus | null): InstallableDecisionModel | null {
  if (!status) return null;
  const ollama = status.offers.filter((offer) => offer.runtime === 'ollama');
  return ollama.find((offer) => offer.isDefault) ?? ollama[0] ?? null;
}

/** The Clef models on the bundled Llama Server that are not on disk yet. */
function llamaServerOffers(status: DecisionInstallStatus | null): InstallableDecisionModel[] {
  return (status?.offers ?? []).filter(
    (offer) => offer.runtime === 'llama_server' && !offer.installed
  );
}

/** A fit worth a visible line: under the minimum, or no GPU. The rest sits in the InfoTip. */
function fitWarning(offer: InstallableDecisionModel): string | null {
  const status = offer.suitability?.status;
  return status === 'below_minimum' || status === 'cpu_only'
    ? (offer.suitability?.message ?? null)
    : null;
}

export interface DecisionModelInstallProps {
  /** Why no model is usable; the first sentence. Left out, the panel opens on what it installs. */
  reason?: DecisionInstallReason | null;
  /**
   * Called once, when an install this panel watched has finished, or when the
   * daemon says the model it offers is installed already (a list read before it
   * was). The caller reads its model list again.
   */
  onInstalled?: () => void;
  /**
   * Say something only when there is something to do: nothing while reading,
   * nothing once the model is installed (unless this panel installed it), and
   * nothing where an install cannot happen (Ollama on another computer). For a
   * surface that offers the install beside other choices, such as the model
   * picker.
   */
  quiet?: boolean;
  /** How often a running install is read again. For tests; 1000 ms otherwise. */
  pollIntervalMs?: number;
}

/**
 * Installs a local decision model through the daemon (`POST /decisions/models/install`):
 * `tev1:0.8b` into the Ollama on this computer, or a Clef model (Clef 27B, Clef-Flash 9B)
 * on the bundled Llama Server, so it works the same in a `biorouter serve` browser,
 * whose page cannot reach that Ollama. Offered, never automatic: the download is the
 * person's to start.
 *
 * It reads `GET /decisions/models/install` once, and every `pollIntervalMs`
 * while an install runs, showing its progress, the check that Ollama answers
 * decisions with the model, and the daemon's own sentence when it fails or when
 * Ollama is not running. A refusal because another install is running joins
 * that one.
 */
export function DecisionModelInstall({
  reason = null,
  onInstalled,
  quiet = false,
  pollIntervalMs = 1000,
}: DecisionModelInstallProps) {
  const [status, setStatus] = useState<DecisionInstallStatus | null>(null);
  const [phase, setPhase] = useState<'loading' | 'ready' | 'missing' | 'error'>('loading');
  const [readError, setReadError] = useState<string | null>(null);
  // A refused start whose sentence the status does not explain (a model it does not install).
  const [startError, setStartError] = useState<string | null>(null);
  const [starting, setStarting] = useState(false);
  // The model the last press asked for, so Retry asks for it again.
  const [lastWanted, setLastWanted] = useState<string | null>(null);
  // Whether this panel saw an install run, so its end can be told from an old one.
  const [watched, setWatched] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const notified = useRef(false);
  const onInstalledRef = useRef(onInstalled);
  onInstalledRef.current = onInstalled;

  const take = useCallback((next: DecisionInstallStatus) => {
    setStatus(next);
    if (installRunning(next.job)) {
      setWatched(true);
      setStartError(null);
    }
  }, []);

  // The first read, and Check again.
  useEffect(() => {
    const controller = new AbortController();
    fetchDecisionInstall(controller.signal)
      .then(({ data, missing }) => {
        if (controller.signal.aborted) return;
        if (missing || !data) {
          setPhase('missing');
          return;
        }
        take(data);
        setReadError(null);
        setPhase('ready');
      })
      .catch((error: unknown) => {
        if (controller.signal.aborted) return;
        setReadError(
          error instanceof DecisionRequestError
            ? error.reason
            : error instanceof Error
              ? error.message.trim() || null
              : refusalText(error)
        );
        setPhase('error');
      });
    return () => controller.abort();
  }, [attempt, take]);

  // While an install runs, read it again every `pollIntervalMs`.
  const running = installRunning(status?.job);
  useEffect(() => {
    if (!running) return;
    const controller = new AbortController();
    const timer = setTimeout(() => {
      fetchDecisionInstall(controller.signal)
        .then(({ data }) => {
          if (!controller.signal.aborted && data) take(data);
        })
        .catch(() => {
          // A missed read is retried by the next tick: keep the last progress shown.
          if (!controller.signal.aborted)
            setStatus((current) => (current ? { ...current } : current));
        });
    }, pollIntervalMs);
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [status, running, pollIntervalMs, take]);

  const offer = defaultOffer(status);
  const justInstalled = watched && status?.job?.state === 'installed';
  // Installed already, but the caller's list was read before it was.
  const alreadyThere = !quiet && !watched && offer?.installed === true;
  useEffect(() => {
    if (notified.current || !(justInstalled || alreadyThere)) return;
    notified.current = true;
    onInstalledRef.current?.();
  }, [justInstalled, alreadyThere]);

  const here = isBrowserSurface() ? copy.hereInBrowser : copy.here;
  const model = offer?.model ?? DEFAULT_MODEL;
  const localOffers = llamaServerOffers(status);
  /** How a model the daemon names reads: its display name when it is one of the offers. */
  const named = (name: string) =>
    status?.offers.find((entry) => entry.model === name)?.displayName ?? name;
  const runtimeOf = (name: string) =>
    status?.offers.find((entry) => entry.model === name)?.runtime ?? 'ollama';

  const start = async (wanted: string = model) => {
    setStarting(true);
    setStartError(null);
    setLastWanted(wanted);
    try {
      take(await startDecisionInstall(wanted));
      setWatched(true);
    } catch (error) {
      const sentence =
        error instanceof DecisionRequestError
          ? (error.reason ?? error.message)
          : error instanceof Error
            ? error.message
            : (refusalText(error) ?? null);
      setStartError(sentence);
      // A busy refusal joins the install that is running; Ollama stopped or
      // elsewhere is said by the status, in the daemon's own words.
      try {
        const { data } = await fetchDecisionInstall();
        if (data) take(data);
      } catch {
        // The start's own sentence stays shown.
      }
    } finally {
      setStarting(false);
    }
  };

  const job = status?.job ?? null;
  const place = status?.ollama ?? null;
  // The daemon keeps the last install's failure until the next one starts. One this
  // panel watched is said whatever followed; an older one only while the model is
  // still not installed, since it may have been installed since (`ollama pull`, or
  // `biorouter models decision pull`, which this daemon does not see).
  const failed = job?.state === 'failed' && (watched || offer?.installed !== true);

  let body: ReactNode = null;
  // The Ollama default's Install, when that is what the panel offers: it sits in one row
  // with the Clef downloads below.
  let install: ReactNode = null;
  let actionable = true;
  if (phase === 'loading' || phase === 'missing') {
    actionable = false;
  } else if (phase === 'error') {
    actionable = false;
    body = (
      <>
        <p role="alert">{copy.readFailed(readError)}</p>
        <div>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={() => setAttempt((n) => n + 1)}
          >
            {copy.checkAgain}
          </Button>
        </div>
      </>
    );
  } else if (job && installRunning(job)) {
    const verifying = job.state === 'verifying';
    const sized = !verifying && job.totalBytes > 0;
    const jobName = named(job.model);
    body = (
      <>
        <p data-testid="decision-install-progress-text">
          {verifying
            ? runtimeOf(job.model) === 'llama_server'
              ? copy.verifyingLocal(jobName)
              : copy.verifying
            : sized
              ? copy.downloaded(
                  jobName,
                  formatInstallBytes(job.completedBytes),
                  formatInstallBytes(job.totalBytes)
                )
              : copy.downloading(jobName)}
        </p>
        <Progress
          size="thin"
          label={copy.installing(jobName)}
          indeterminate={!sized}
          value={sized ? job.completedBytes : 0}
          max={sized ? job.totalBytes : 100}
          minVisiblePercent={2}
          data-testid="decision-install-progress"
        />
      </>
    );
  } else if (place && place.state === 'not_running') {
    body = (
      <>
        <p>{place.message}</p>
        <div className="flex flex-wrap gap-2">
          <Button
            type="button"
            variant="secondary"
            size="sm"
            data-testid="decision-install-get-ollama"
            onClick={() => void openInBrowser(OLLAMA_DOWNLOAD_URL)}
          >
            {copy.getOllama}
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            data-testid="decision-install-check-again"
            onClick={() => {
              setStartError(null);
              setAttempt((n) => n + 1);
            }}
          >
            {copy.checkAgain}
          </Button>
        </div>
      </>
    );
  } else if (place && place.state !== 'running') {
    // Ollama on another computer, or OLLAMA_HOST unreadable: nothing to press.
    actionable = false;
    body = <p data-testid="decision-install-elsewhere">{place.message}</p>;
  } else if (startError || failed) {
    body = (
      <>
        <p role="alert" data-testid="decision-install-error">
          {startError ?? job?.error}
        </p>
        <div>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            disabled={starting}
            data-testid="decision-install-retry"
            onClick={() => void start(startError ? (lastWanted ?? model) : (job?.model ?? model))}
          >
            {copy.retry}
          </Button>
        </div>
      </>
    );
  } else if (justInstalled || offer?.installed) {
    actionable = justInstalled;
    body = (
      <p data-testid="decision-install-done">
        {copy.installed(justInstalled && job ? named(job.model) : model)}
      </p>
    );
  } else {
    // One primary action and one quiet glyph beside it: what the model is moves into
    // the InfoTip, after the button (never inside it).
    install = (
      <div className="flex items-center">
        <Button
          type="button"
          variant="secondary"
          size="sm"
          disabled={starting}
          aria-busy={starting || undefined}
          data-testid="decision-install-start"
          onClick={() => void start(model)}
        >
          {copy.install(model)}
        </Button>
        <InfoTip
          label={model}
          help={copy.about(bareSize(offer?.approxSize), here)}
          data-testid="decision-install-about"
        />
      </div>
    );
  }

  // The Clef models on the bundled Llama Server, whatever Ollama's state: one Download each,
  // with what it is in the InfoTip and a visible line only when it hardly fits this computer.
  const showLocal = phase === 'ready' && !installRunning(job) && localOffers.length > 0;
  const local = showLocal ? (
    <ul className="flex flex-wrap items-start gap-x-3 gap-y-2" data-testid="decision-install-local">
      {localOffers.map((entry) => {
        const fit = fitWarning(entry);
        return (
          <li key={entry.model} className="flex flex-col gap-1">
            <div className="flex items-center">
              <Button
                type="button"
                variant="secondary"
                size="sm"
                disabled={starting}
                data-testid={`decision-install-local-${entry.model}`}
                onClick={() => void start(entry.model)}
              >
                {copy.download(entry.displayName)}
              </Button>
              <InfoTip
                label={entry.displayName}
                help={copy.aboutLocal(
                  bareSize(entry.approxSize),
                  here,
                  entry.readsImages,
                  fit ? null : (entry.suitability?.message ?? null)
                )}
                data-testid={`decision-install-local-about-${entry.model}`}
              />
            </div>
            {fit ? (
              <p
                className="text-text-warning"
                data-testid={`decision-install-local-fit-${entry.model}`}
              >
                {fit}
              </p>
            ) : null}
          </li>
        );
      })}
    </ul>
  ) : null;

  // Every install the panel offers, in one row that wraps: the Ollama default first, then
  // each Clef download, so no offer sits below the others (M6-8b).
  const offers =
    install || local ? (
      <div
        className="flex flex-wrap items-start gap-x-3 gap-y-2"
        data-testid="decision-install-offers"
      >
        {install}
        {local}
      </div>
    ) : null;

  if (quiet && !actionable && !local) return null;
  const why =
    reason === 'private'
      ? copy.why.private(here)
      : reason === 'crew'
        ? copy.why.crew(here)
        : reason === 'none'
          ? copy.why.none
          : null;
  if (!why && !body && !offers) return null;

  // `unclamped`: the panel is one sentence and its install buttons, never prose, and the
  // notice ceiling folded the Clef downloads behind "Show more" in the Monitors dialog, so
  // only the Ollama default could be seen (M6-8b). A fold may hide words, never the offers.
  return (
    <Note tone="neutral" role="status" testId="decision-model-install" unclamped>
      <div className="flex flex-col gap-2">
        {why ? <p data-testid="decision-install-why">{why}</p> : null}
        {body}
        {offers}
      </div>
    </Note>
  );
}

export default DecisionModelInstall;
