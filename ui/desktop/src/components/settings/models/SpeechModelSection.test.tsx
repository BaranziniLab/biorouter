import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { BROWSER_SURFACE_MARKER } from '../../../utils/surface';
import type { CaptureOptions } from '../../dictation/capture';
import { DICTATION_ACTIONS, DICTATION_MESSAGES } from '../../dictation/copy';
import { resetSharedOriginNoticeForTests } from '../../dictation/sharedOriginGate';
import type {
  DictationApi,
  DictationModelsApi,
  DictationResult,
  DictationStatus,
} from '../../dictation/dictationApi';
import {
  DICTATION_VIEWER_KEY,
  readDictationViewer,
  resetDictationStoreForTests,
} from '../../dictation/dictationStore';
import { managedPolicySentences } from '../../privacy/ManagedPolicyNote';
import { DICTIONARY_LABELS, DICTIONARY_MESSAGES } from '../../dictionary/copy';
import { answer, listing, scan, settings } from '../../dictionary/dictionaryTestKit';
import { resetDictionaryStoreForTests } from '../../dictionary/useDictionary';
import { resetSuggestionScanForTests } from '../../dictionary/useSuggestionScan';
import { SETTINGS_GROUP_IDS, SETTINGS_SECTION_IDS } from '../settingsSections';
import { menuKeys } from '../../../test/menuKeys';
import { TYPES_CHARACTERS } from '../../../shortcuts/systemKeys';
import { WINDOW_SETTING_CHANGED_EVENT } from '../../../settings/windowSettingChanged';
import { speechModelsCopy as copy } from './copy';

const activation = vi.hoisted(() => ({
  ready: true,
  checked: true,
  disabled: false,
  showChoice: true,
  needsSave: false,
  help: 'Terms from chats are suggested.',
  setChecked: vi.fn(),
  startInstall: vi.fn(),
  activationFailed: false,
  savedChoiceDiffered: false,
  saving: false,
  retryActivation: vi.fn(),
}));
vi.mock('../../dictionary/activationChoice', () => ({
  useDictionaryActivationChoice: () => activation,
}));
/**
 * The Dictionary routes the dictionary rows read and write, and the host's provider a `serve`
 * browser states with them (`userActionHeaders()`). The scan's progress is read once the
 * **Recent chats** row shows, while **Suggest words from my messages** is on.
 */
const dictionaryApi = vi.hoisted(() => ({
  getDictionarySettings: vi.fn(),
  changeDictionarySettings: vi.fn(),
  listDictionaryEntries: vi.fn(),
  readConfig: vi.fn(),
  getDictionarySuggestionScan: vi.fn(),
  // The dictation history group at the section's end (DD-96).
  getDictationHistorySettings: vi.fn(),
  changeDictationHistorySettings: vi.fn(),
}));
vi.mock('../../../api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../api')>()),
  ...dictionaryApi,
}));
import SpeechModelSection, { MIC_TEST_MS, meterPercent } from './SpeechModelSection';
import {
  removeSpeechModel,
  resetSpeechModelsForTests,
  testDictationSpeed,
} from './speechModelStore';

/**
 * Models > Speech models (DD-66, PR-18), rendered with fake daemons: the status store's
 * API and the model routes' API. The rows' anatomy and their geometry are measured in a real
 * layout engine by `modelsGeometry.browser.test.tsx`; this file holds what each row offers, what
 * it sends, and the sentences it shows.
 */

const capture = vi.hoisted(() => ({
  options: null as null | CaptureOptions,
  cancel: vi.fn(),
  fail: null as null | Error,
}));

vi.mock('../../dictation/capture', async (importOriginal) => {
  const real = await importOriginal<typeof import('../../dictation/capture')>();
  return {
    ...real,
    startCapture: vi.fn(async (options: CaptureOptions) => {
      if (capture.fail) throw capture.fail;
      capture.options = options;
      return {
        sampleRate: 16000,
        mode: 'worklet' as const,
        timings: {},
        stop: async () => undefined,
        cancel: capture.cancel,
        ended: new Promise<'stopped' | 'track-ended'>(() => undefined),
        closed: Promise.resolve(),
      };
    }),
  };
});

/** This window's dictation, as `dictationSession.ts` reports it to Settings. */
const session = vi.hoisted(() => ({ running: false, listeners: new Set<() => void>() }));

vi.mock('../../dictation/dictationSession', async (importOriginal) => {
  const real = await importOriginal<typeof import('../../dictation/dictationSession')>();
  return {
    ...real,
    isDictationRunning: () => session.running,
    subscribeDictationRunning: (listener: () => void) => {
      session.listeners.add(listener);
      return () => session.listeners.delete(listener);
    },
  };
});

function setDictating(running: boolean) {
  act(() => {
    session.running = running;
    for (const listener of [...session.listeners]) listener();
  });
}

const TURBO = 'whisper-large-v3-turbo-q5_0';
const SMALL = 'whisper-small.en-q8_0';
const FOLDER = '/Users/wgu/.local/share/biorouter/dictation/models';
const allowed = { allowed: true, reason: null };

const model = (
  id: string,
  overrides: Partial<DictationStatus['models'][number]> = {}
): DictationStatus['models'][number] => ({
  id,
  display_name: id === TURBO ? 'Whisper large-v3-turbo (q5_0)' : 'Whisper small.en (q8_0)',
  installed: false,
  bytes: id === TURBO ? 574_041_195 : 264_477_561,
  location: null,
  superseded: false,
  suitability: id === TURBO ? 'recommended' : 'suitable',
  recommended: id === TURBO,
  ...overrides,
});

/** Both models installed in this account's folder. */
const both = () => [
  model(TURBO, { installed: true, location: 'user' }),
  model(SMALL, { installed: true, location: 'user' }),
];

function status(overrides: Partial<DictationStatus> = {}): DictationStatus {
  return {
    engine: {
      compiled: true,
      state: 'stopped',
      backend: 'metal',
      device: 'Apple M4 Max',
      threads: 8,
      missing_cpu_features: [],
      rss_bytes: null,
    },
    models: [model(TURBO), model(SMALL)],
    active_model: null,
    language: 'en',
    install: allowed,
    install_job: null,
    policy: {
      managed: false,
      enabled: allowed,
      capture: allowed,
      install: allowed,
      external_engine: allowed,
      dictionary: allowed,
      agent_writes: allowed,
      allowed_models: null,
    },
    limits: { max_seconds: 600, max_chunk_bytes: 65536, max_streams: 4 },
    queue: { streams: 0, segments: 0 },
    account: 'wgu',
    host: 'mac',
    models_dir: FOLDER,
    ...overrides,
  };
}

const ok = <T,>(data: T, code = 200): DictationResult<T> => ({ ok: true, status: code, data });

/** `GET /dictation/history/settings`: the history on, public by default off, every write allowed. */
const historySettings = () => ({
  keep_history: true,
  public_by_default: false,
  authority: {
    list_private: allowed,
    write: allowed,
    tier_change: allowed,
    raise_settings: allowed,
  },
});

/** The status with `policy.history`, which the renderer's status type does not name yet. */
const withHistoryPolicy = (history: { allowed: boolean; reason: string | null }) =>
  ({ ...status().policy, managed: true, history }) as DictationStatus['policy'];

let current: DictationStatus;
let statusApi: DictationApi;
let modelsApi: DictationModelsApi;
const revealFolder = vi.fn(async () => true);

function serve(next: DictationStatus) {
  current = next;
  statusApi = {
    status: vi.fn(async () => ok(current)),
  } as unknown as DictationApi;
  resetDictationStoreForTests(statusApi);
}

function models(overrides: Partial<DictationModelsApi> = {}) {
  modelsApi = {
    install: vi.fn(async (id: string) => ok({ model: id, phase: 'downloading' as const }, 202)),
    cancel: vi.fn(async () => ok({ cancelled: true })),
    remove: vi.fn(async (id: string) => ok({ removed: [id] })),
    select: vi.fn(async () => ok({ active_model: TURBO, language: 'en' })),
    rescan: vi.fn(async () => ok({ added: [], unrecognized: [] })),
    // The daemon's factor is the timed decode over the 5.5 s clip.
    bench: vi.fn(async () => ok({ model: TURBO, rtf: 281 / 5500, elapsed_ms: 281 })),
    ...overrides,
  };
  resetSpeechModelsForTests(modelsApi);
}

function desktop({ local = true }: { local?: boolean } = {}) {
  Object.assign(window, {
    appConfig: {
      get: (key: string) =>
        key === 'BIOROUTER_LOCAL_BACKEND'
          ? local
          : key === 'BIOROUTER_API_HOST'
            ? local
              ? 'http://127.0.0.1:4567'
              : 'https://lab.example:8765'
            : undefined,
    },
    electron: {
      platform: 'darwin',
      dictationMicStatus: vi.fn(async () => 'granted'),
      dictationMicRequest: vi.fn(async () => true),
      dictationOpenMicSettings: vi.fn(async () => true),
      dictationShowModelsFolder: revealFolder,
    },
  });
}

async function renderSection() {
  const view = render(<SpeechModelSection />);
  await screen.findByTestId('speech-privacy-line');
  return view;
}

const row = (id: string) => screen.getByTestId(`speech-model-${id}`);

beforeEach(() => {
  activation.ready = true;
  activation.activationFailed = false;
  activation.savedChoiceDiffered = false;
  activation.saving = false;
  activation.needsSave = false;
  activation.retryActivation.mockClear();
  resetSharedOriginNoticeForTests();
  window.localStorage.removeItem(DICTATION_VIEWER_KEY);
  capture.options = null;
  capture.fail = null;
  capture.cancel.mockClear();
  revealFolder.mockClear();
  session.running = false;
  desktop();
  serve(status());
  models();
  resetDictionaryStoreForTests();
  resetSuggestionScanForTests();
  dictionaryApi.getDictionarySettings.mockReset().mockResolvedValue(answer(200, settings()));
  dictionaryApi.changeDictionarySettings.mockReset().mockResolvedValue(answer(200, settings()));
  dictionaryApi.listDictionaryEntries.mockReset().mockResolvedValue(listing([]));
  dictionaryApi.readConfig.mockReset().mockResolvedValue({ data: null });
  dictionaryApi.getDictionarySuggestionScan.mockReset().mockResolvedValue(answer(200, scan()));
  dictionaryApi.getDictationHistorySettings
    .mockReset()
    .mockResolvedValue(answer(200, historySettings()));
  dictionaryApi.changeDictationHistorySettings
    .mockReset()
    .mockResolvedValue(answer(200, historySettings()));
});

afterEach(() => {
  delete document.documentElement.dataset.biorouterSurface;
  vi.useRealTimers();
});

describe('Speech models in Settings', () => {
  it('is one section of the Models tab, with the id the dictation deep link scrolls to', async () => {
    const { container } = await renderSection();
    const section = container.querySelector(`#${SETTINGS_SECTION_IDS.dictation}`);
    expect(section).not.toBeNull();
    expect(
      within(section as HTMLElement).getByRole('heading', { name: copy.section })
    ).toBeInTheDocument();
  });

  it('shows models on a serve browser without a host folder reveal action', async () => {
    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    await renderSection();
    expect(screen.getByTestId('speech-privacy-line')).toBeInTheDocument();
    expect(statusApi.status).toHaveBeenCalled();
    expect(
      within(screen.getByTestId('speech-model-folder')).queryByRole('button', {
        name: copy.showInFinder,
      })
    ).toBeNull();
    expect(revealFolder).not.toHaveBeenCalled();
  });

  it('shows the origin notice before the first browser microphone test and starts from its acknowledgement', async () => {
    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    const user = userEvent.setup();
    await renderSection();
    await user.click(screen.getByRole('button', { name: copy.testMicrophone }));
    expect(capture.options).toBeNull();
    expect(
      screen.getByText(/Your browser's microphone permission covers every page at/)
    ).toBeVisible();
    await user.click(screen.getByTestId('shared-origin-acknowledge'));
    expect(capture.options).not.toBeNull();
  });

  it('says where speech is transcribed in visible text, never an InfoTip (DD-92)', async () => {
    await renderSection();
    expect(screen.getByTestId('speech-privacy-line')).toHaveTextContent(
      'Speech is transcribed by Biorouter on this computer. Audio is not saved.'
    );
  });

  it('names the backend host, and offers no Show in Finder, on an external backend', async () => {
    desktop({ local: false });
    serve(status({ host: 'lab-gpu-1' }));
    await renderSection();
    expect(screen.getByTestId('speech-privacy-line')).toHaveTextContent(
      "Audio is transcribed on lab-gpu-1, the computer running Biorouter's service. Models install there, not on this device."
    );
    expect(screen.queryByRole('button', { name: copy.showInFinder })).not.toBeInTheDocument();
  });

  it('reads the status once when it opens', async () => {
    await renderSection();
    expect(statusApi.status).toHaveBeenCalledTimes(1);
  });
});

describe('the model rows', () => {
  it('keeps first Install disabled while the dictionary choice is loading', async () => {
    activation.ready = false;
    await renderSection();
    expect(
      within(row(TURBO)).getByRole('button', { name: 'Install Whisper large-v3-turbo (q5_0)' })
    ).toBeDisabled();
    expect(modelsApi.install).not.toHaveBeenCalled();
  });
  it('offers Install with each model’s size, languages and the recommendation', async () => {
    await renderSection();
    expect(
      within(row(TURBO)).getByText(/574 MB · Many languages · Recommended for this computer/)
    ).toBeInTheDocument();
    expect(within(row(SMALL)).getByText(/264 MB · English only/)).toBeInTheDocument();
    expect(
      within(row(TURBO)).getByRole('button', { name: 'Install Whisper large-v3-turbo (q5_0)' })
    ).toBeEnabled();
  });

  it('installs on a click, and shows the download’s progress with a Cancel', async () => {
    const user = userEvent.setup();
    await renderSection();
    current = status({
      install_job: {
        model: TURBO,
        bytes_done: 287_020_597,
        bytes_total: 574_926_293,
        bytes_per_second: 30_000_000,
        phase: 'downloading',
        error: null,
      },
    });
    expect(within(row(TURBO)).getByText(/^574 MB · /)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Install Whisper large-v3-turbo (q5_0)' }));
    expect(modelsApi.install).toHaveBeenCalledWith(TURBO);
    // The job also fetches the voice detector, so its total is 575 MB; the row counts the
    // model's own megabytes, against the 574 MB it showed before the click.
    expect(
      await within(row(TURBO)).findByText('Downloading 49% · 286 of 574 MB')
    ).toBeInTheDocument();
    expect(within(row(TURBO)).getByRole('progressbar')).toHaveAttribute('aria-valuenow', '49');
    // One install at a time: the other model waits.
    expect(within(row(SMALL)).getByRole('button', { name: /^Install / })).toBeDisabled();

    await user.click(
      within(row(TURBO)).getByRole('button', { name: `Cancel ${model(TURBO).display_name}` })
    );
    expect(modelsApi.cancel).toHaveBeenCalledWith(TURBO);
  });

  it('shows no count while the installer connects, when the daemon reports the job at its total', async () => {
    serve(
      status({
        install_job: {
          model: SMALL,
          bytes_done: 264_477_561,
          bytes_total: 264_477_561,
          bytes_per_second: 0,
          phase: 'downloading',
          error: null,
        },
      })
    );
    await renderSection();
    expect(within(row(SMALL)).getByText(copy.downloadingUncounted)).toBeInTheDocument();
    expect(within(row(SMALL)).queryByText(/100%/)).not.toBeInTheDocument();
    expect(within(row(SMALL)).getByRole('progressbar')).not.toHaveAttribute('aria-valuenow');
  });

  it('asks before installing a model the daemon rated too slow (MSG-TOO-SLOW-SETTINGS)', async () => {
    const user = userEvent.setup();
    serve(status({ models: [model(TURBO, { suitability: 'too_slow' }), model(SMALL)] }));
    await renderSection();
    expect(within(row(TURBO)).getByText('Slow on this computer')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Install Whisper large-v3-turbo (q5_0)' }));
    const dialog = await screen.findByRole('dialog');
    expect(dialog).toHaveTextContent(
      'Whisper large-v3-turbo (q5_0) may be too slow for dictation on this computer. After you install it, Test speed measures it. Install it anyway?'
    );
    expect(modelsApi.install).not.toHaveBeenCalled();
    await user.click(within(dialog).getByRole('button', { name: 'Install anyway' }));
    await waitFor(() => expect(modelsApi.install).toHaveBeenCalledWith(TURBO));
  });

  it('draws the Models page’s chip and Check on an installed model only, not while it downloads', async () => {
    // The Models page hands each row its status chip and Check; Check all lists the installed
    // speech models, so an installed row must show what a check found.
    const slot = vi.fn((id: string) => <span data-testid={`slot-${id}`}>CHIP</span>);
    serve(
      status({
        models: [model(TURBO, { installed: true, location: 'user' }), model(SMALL)],
        active_model: TURBO,
      })
    );
    const view = render(<SpeechModelSection rowSlot={slot} />);
    await screen.findByTestId('speech-privacy-line');
    const chip = within(row(TURBO)).getByTestId(`slot-${TURBO}`);
    // Last in the row, as on the chat and decision rows, so the chips share one column.
    expect(chip.parentElement).toHaveClass('br-local-model-actions');
    expect(chip.parentElement?.lastElementChild).toBe(chip);
    expect(within(row(SMALL)).queryByTestId(`slot-${SMALL}`)).toBeNull();
    expect(slot).not.toHaveBeenCalledWith(SMALL);
    view.unmount();

    // An Update downloading over the installed copy shows its progress, not a chip.
    serve(
      status({
        models: [model(TURBO, { installed: true, location: 'user', superseded: true })],
        active_model: TURBO,
        install_job: {
          model: TURBO,
          bytes_done: 1_000_000,
          bytes_total: 574_926_293,
          bytes_per_second: 30_000_000,
          phase: 'downloading',
          error: null,
        },
      })
    );
    render(<SpeechModelSection rowSlot={slot} />);
    await screen.findByTestId('speech-privacy-line');
    expect(within(row(TURBO)).getByRole('progressbar')).toBeInTheDocument();
    expect(within(row(TURBO)).queryByTestId(`slot-${TURBO}`)).toBeNull();
  });

  it('draws no chip at all without the Models page’s slot', async () => {
    serve(status({ models: both(), active_model: TURBO }));
    await renderSection();
    expect(within(row(TURBO)).queryByText('CHIP')).toBeNull();
  });

  it('shows In use on the active model, and Use on another installed one', async () => {
    const user = userEvent.setup();
    serve(
      status({
        models: [
          model(TURBO, { installed: true, location: 'user' }),
          model(SMALL, { installed: true, location: 'user' }),
        ],
        active_model: TURBO,
      })
    );
    await renderSection();
    expect(within(row(TURBO)).getByText(copy.inUse)).toBeInTheDocument();
    expect(within(row(TURBO)).queryByRole('button', { name: /^Use / })).not.toBeInTheDocument();
    await user.click(
      within(row(SMALL)).getByRole('button', { name: 'Use Whisper small.en (q8_0)' })
    );
    expect(modelsApi.select).toHaveBeenCalledWith({ model: SMALL });
  });

  async function openRemove(id: string) {
    const user = userEvent.setup();
    await user.click(
      within(row(id)).getByRole('button', { name: copy.more(model(id).display_name) })
    );
    await user.click(await screen.findByRole('menuitem', { name: copy.remove }));
    return { user, dialog: await screen.findByRole('dialog') };
  }

  it('removes after MSG-REMOVE-CONFIRM, from the row’s menu', async () => {
    serve(status({ models: both(), active_model: TURBO }));
    await renderSection();
    const { user, dialog } = await openRemove(SMALL);
    expect(dialog).toHaveTextContent(`Remove Whisper small.en (q8_0) from ${FOLDER}?`);
    expect(dialog).not.toHaveTextContent('in use');
    await user.click(within(dialog).getByRole('button', { name: copy.remove }));
    await waitFor(() => expect(modelsApi.remove).toHaveBeenCalledWith(SMALL));
  });

  it('shows a letter on every item of the row’s menu, and the letter runs it', async () => {
    serve(status({ models: both(), active_model: TURBO }));
    await renderSection();
    const user = userEvent.setup();
    await user.click(
      within(row(SMALL)).getByRole('button', { name: copy.more(model(SMALL).display_name) })
    );
    const menu = await screen.findByRole('menu');
    expect(menuKeys(menu)).toEqual([
      [copy.use, 'S'],
      [copy.remove, 'Backspace'],
    ]);
    await user.keyboard('s');
    await waitFor(() => expect(modelsApi.select).toHaveBeenCalledWith({ model: SMALL }));
  });

  it('says which model takes the place of the one in use before removing it', async () => {
    serve(status({ models: both(), active_model: TURBO }));
    await renderSection();
    const { user, dialog } = await openRemove(TURBO);
    expect(dialog).toHaveTextContent(
      `Remove Whisper large-v3-turbo (q5_0) from ${FOLDER}? It is the model in use, so dictation will switch to Whisper small.en (q8_0).`
    );
    await user.click(within(dialog).getByRole('button', { name: copy.remove }));
    await waitFor(() => expect(modelsApi.remove).toHaveBeenCalledWith(TURBO));
  });

  it('says dictation stops working when no installed model can take the place of the one in use', async () => {
    serve(
      status({
        models: [model(TURBO, { installed: true, location: 'user' }), model(SMALL)],
        active_model: TURBO,
      })
    );
    await renderSection();
    const { dialog } = await openRemove(TURBO);
    expect(dialog).toHaveTextContent(
      `Remove Whisper large-v3-turbo (q5_0) from ${FOLDER}? It is the model in use and no other installed model can take its place, so dictation will not work until you install one.`
    );
  });

  it('names the folder of a copy Remove cannot reach, and offers no Remove', async () => {
    const user = userEvent.setup();
    serve(
      status({
        models: [model(TURBO, { installed: true, location: 'system' }), model(SMALL)],
        active_model: TURBO,
      })
    );
    await renderSection();
    expect(within(row(TURBO)).getByText(/In the shared folder/)).toBeInTheDocument();
    await user.click(
      within(row(TURBO)).getByRole('button', { name: copy.more(model(TURBO).display_name) })
    );
    expect(await screen.findByRole('menu')).toBeInTheDocument();
    expect(screen.queryByRole('menuitem', { name: copy.remove })).not.toBeInTheDocument();
  });

  it('offers Update for an earlier revision', async () => {
    const user = userEvent.setup();
    serve(
      status({
        models: [
          model(TURBO, { installed: true, location: 'user', superseded: true }),
          model(SMALL),
        ],
        active_model: TURBO,
      })
    );
    await renderSection();
    expect(within(row(TURBO)).getByText(/A newer revision exists/)).toBeInTheDocument();
    await user.click(
      within(row(TURBO)).getByRole('button', { name: 'Update Whisper large-v3-turbo (q5_0)' })
    );
    expect(modelsApi.install).toHaveBeenCalledWith(TURBO);
  });

  it('shows a failed install’s sentence on its row, with Install there to try again', async () => {
    serve(
      status({
        install_job: {
          model: SMALL,
          bytes_done: 1,
          bytes_total: 2,
          bytes_per_second: 1,
          phase: 'failed',
          error: 'Installing Whisper small.en (q8_0) needs 0.5 GB free on /; 0.1 GB is available.',
        },
      })
    );
    await renderSection();
    expect(within(row(SMALL)).getByRole('alert')).toHaveTextContent(
      'Installing Whisper small.en (q8_0) needs 0.5 GB free on /; 0.1 GB is available.'
    );
    expect(within(row(SMALL)).getByRole('button', { name: /^Install / })).toBeEnabled();
  });

  it('says a failure in ink with its command as code, and a cancel as a muted record', async () => {
    serve(
      status({
        install_job: {
          model: SMALL,
          bytes_done: 0,
          bytes_total: 2,
          bytes_per_second: 0,
          phase: 'failed',
          error:
            "This computer cannot reach Biorouter's model repository. On a computer that can, run `biorouter dictation urls` and download the files it lists.",
        },
      })
    );
    const { unmount } = await renderSection();
    const failure = within(row(SMALL)).getByRole('alert');
    // Red is rare (design.md 9.14): a failure's sentence is ink, not a paragraph in a status hue.
    expect(failure).toHaveClass('text-text-default');
    expect(failure).not.toHaveClass('text-text-warning');
    expect(failure.textContent).not.toContain('`');
    expect(failure.querySelector('code')).toHaveTextContent('biorouter dictation urls');
    unmount();

    serve(
      status({
        install_job: {
          model: SMALL,
          bytes_done: 1,
          bytes_total: 2,
          bytes_per_second: 0,
          phase: 'failed',
          error: 'The install was canceled.',
        },
      })
    );
    await renderSection();
    expect(within(row(SMALL)).queryByRole('alert')).toBeNull();
    const note = within(row(SMALL)).getByText('The install was canceled.');
    expect(note).toHaveAttribute('role', 'status');
    expect(note).toHaveClass('text-text-muted');
    expect(within(row(SMALL)).getByRole('button', { name: /^Install / })).toBeEnabled();
  });

  it('shows status.install.reason in place of every Install button when the daemon refuses it', async () => {
    const reason =
      "Speech models are installed by a person from Biorouter's Settings; an agent cannot install one.";
    serve(status({ install: { allowed: false, reason } }));
    await renderSection();
    expect(screen.getByTestId('speech-install-refusal')).toHaveTextContent(reason);
    expect(screen.queryByRole('button', { name: /^Install / })).not.toBeInTheDocument();
  });
});

describe('managed policy (ManagedPolicyNote)', () => {
  const off = {
    allowed: false,
    reason: "Dictation is turned off on this computer by your organization's managed policy.",
  };

  it('says what the policy turns off, and locks the rows it locks', async () => {
    serve(
      status({
        install: off,
        policy: { ...status().policy, managed: true, enabled: off },
      })
    );
    await renderSection();
    expect(screen.getByTestId('managed-policy-note')).toHaveTextContent(off.reason);
    // The refusal is the policy's, so it is said once, in the note.
    expect(screen.queryByTestId('speech-install-refusal')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /^Install / })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: copy.rescan })).toBeDisabled();
    expect(screen.getByRole('button', { name: copy.testMicrophone })).toBeDisabled();
    expect(screen.getByRole('button', { name: copy.testSpeed })).toBeDisabled();
  });

  it('lists the models an organization allows and marks the others', async () => {
    serve(
      status({
        install: {
          allowed: false,
          reason:
            "Your organization's managed policy allows only these speech models here: whisper-small.en-q8_0.",
        },
        policy: { ...status().policy, managed: true, allowed_models: [SMALL] },
      })
    );
    await renderSection();
    expect(screen.getByTestId('managed-policy-note')).toHaveTextContent(
      "Your organization's managed policy allows only these speech models here: whisper-small.en-q8_0."
    );
    expect(within(row(TURBO)).getByText(copy.notAllowed)).toBeInTheDocument();
    expect(within(row(TURBO)).queryByRole('button', { name: /^Install / })).not.toBeInTheDocument();
    expect(within(row(SMALL)).getByRole('button', { name: /^Install / })).toBeEnabled();
  });

  it('turns off the microphone test alone when only live capture is off', async () => {
    const capture = {
      allowed: false,
      reason:
        "Your organization's managed policy turns off live microphone dictation on this computer. Transcribing a recording still works.",
    };
    serve(status({ policy: { ...status().policy, managed: true, capture } }));
    await renderSection();
    expect(screen.getByRole('button', { name: copy.testMicrophone })).toBeDisabled();
    expect(screen.getAllByRole('button', { name: /^Install / })).toHaveLength(2);
    expect(screen.getByTestId('managed-policy-note')).toHaveTextContent(capture.reason);
  });

  it('says nothing for a policy that narrows nothing, and words each refused door', () => {
    const policy = status().policy;
    expect(managedPolicySentences({ ...policy, managed: true })).toEqual([]);
    expect(managedPolicySentences({ ...policy, managed: false, allowed_models: [] })).toEqual([]);
    expect(
      managedPolicySentences({
        ...policy,
        managed: true,
        allowed_models: [],
        install: { allowed: false, reason: null },
      })
    ).toEqual([
      "Your organization's managed policy turns off model downloads on this computer. Speech models come only from <folder>; ask your administrator to place one there.",
      "Your organization's managed policy allows only these speech models here: none.",
    ]);
  });
});

describe('the folder, language, microphone and speed rows', () => {
  it('shows the folder and the account, opens it in Finder, and Rescans with no argument', async () => {
    const user = userEvent.setup();
    models({
      rescan: vi.fn(async () => ok({ added: [SMALL, 'silero-vad-v6.2.0'], unrecognized: [] })),
    });
    await renderSection();
    const folder = screen.getByTestId('speech-model-folder');
    expect(folder).toHaveTextContent(`${FOLDER} · account wgu`);
    await user.click(within(folder).getByRole('button', { name: copy.showInFinder }));
    expect(revealFolder).toHaveBeenCalledWith(FOLDER);
    await user.click(within(folder).getByRole('button', { name: copy.rescan }));
    expect(modelsApi.rescan).toHaveBeenCalledWith();
    expect(await within(folder).findByRole('status')).toHaveTextContent(
      'Installed Whisper small.en (q8_0), Silero voice detector v6.2.0 from the model folder.'
    );
  });

  it('says Show in Explorer on Windows', async () => {
    Object.assign(window.electron, { platform: 'win32' });
    await renderSection();
    expect(screen.getByRole('button', { name: copy.showInExplorer })).toBeInTheDocument();
  });

  const englishRefusal = (message: string) => ({
    ok: false as const,
    status: 409,
    error: { code: 'languageUnsupported', message },
    retryAfterS: null,
  });

  it('saves a language with a multilingual model in use', async () => {
    const user = userEvent.setup();
    models({ select: vi.fn(async () => ok({ active_model: TURBO, language: 'de' })) });
    serve(
      status({ models: [model(TURBO, { installed: true, location: 'user' })], active_model: TURBO })
    );
    await renderSection();
    const language = screen.getByTestId('speech-language');
    await user.click(within(language).getByRole('button', { name: /^Language/ }));
    expect(await screen.findByRole('menuitemradio', { name: 'Tibetan' })).toBeInTheDocument();
    await user.click(screen.getByRole('menuitemradio', { name: 'German' }));
    expect(modelsApi.select).toHaveBeenCalledWith({ language: 'de' });
  });

  it('offers no other language while an English only model is in use, and says why', async () => {
    serve(
      status({
        models: [model(TURBO), model(SMALL, { installed: true, location: 'user' })],
        active_model: SMALL,
      })
    );
    await renderSection();
    const language = screen.getByTestId('speech-language');
    expect(within(language).getByRole('button', { name: /^Language/ })).toBeDisabled();
    expect(language).toHaveTextContent(
      'Whisper small.en (q8_0) understands only English. To dictate in another language, use a multilingual model.'
    );
  });

  it('warns when the saved language is one the English only model in use refuses', async () => {
    const user = userEvent.setup();
    models({ select: vi.fn(async () => ok({ active_model: SMALL, language: 'en' })) });
    serve(
      status({
        models: [model(TURBO), model(SMALL, { installed: true, location: 'user' })],
        active_model: SMALL,
        language: 'de',
      })
    );
    await renderSection();
    const language = screen.getByTestId('speech-language');
    expect(within(language).getByRole('status')).toHaveTextContent(
      'Whisper small.en (q8_0) understands only English. Choose a multilingual model for other languages, or set the language to English.'
    );
    await user.click(within(language).getByRole('button', { name: /^Language/ }));
    const items = await screen.findAllByRole('menuitemradio');
    expect(items.map((item) => item.textContent)).toEqual(['English', 'German']);
    await user.click(screen.getByRole('menuitemradio', { name: 'English' }));
    expect(modelsApi.select).toHaveBeenCalledWith({ language: 'en' });
  });

  it('words a refused language with the display name, never the catalog id', async () => {
    const user = userEvent.setup();
    models({
      select: vi.fn(async () =>
        englishRefusal(
          `${SMALL} understands only English. Choose a multilingual model for other languages, or set the language to English.`
        )
      ),
    });
    // The page thinks turbo is in use; the daemon has small.en, which the next read shows.
    serve(status({ models: both(), active_model: TURBO }));
    await renderSection();
    current = status({ models: both(), active_model: SMALL });
    const language = screen.getByTestId('speech-language');
    await user.click(within(language).getByRole('button', { name: /^Language/ }));
    await user.click(await screen.findByRole('menuitemradio', { name: 'German' }));
    expect(modelsApi.select).toHaveBeenCalledWith({ language: 'de' });
    const alert = await within(language).findByRole('alert');
    expect(alert).toHaveTextContent(
      'Whisper small.en (q8_0) understands only English. Choose a multilingual model for other languages, or set the language to English.'
    );
    expect(alert).not.toHaveTextContent(SMALL);
  });

  it('lists the microphones the browser reports and keeps the choice for this viewer', async () => {
    const user = userEvent.setup();
    const enumerateDevices = vi.fn(async () => [
      { kind: 'audioinput', deviceId: 'default', label: 'Default', groupId: 'a' },
      { kind: 'audioinput', deviceId: 'mic-1', label: 'MacBook Pro Microphone', groupId: 'a' },
      { kind: 'videoinput', deviceId: 'cam', label: 'Camera', groupId: 'b' },
    ]);
    Object.defineProperty(navigator, 'mediaDevices', {
      configurable: true,
      value: { enumerateDevices, addEventListener: vi.fn(), removeEventListener: vi.fn() },
    });
    await renderSection();
    const microphone = screen.getByTestId('speech-microphone');
    // Named by the row's label and the chosen device.
    await user.click(
      within(microphone).getByRole('button', { name: `${copy.microphone} ${copy.systemDefault}` })
    );
    expect(
      await screen.findByRole('menuitemradio', { name: copy.systemDefault })
    ).toBeInTheDocument();
    expect(screen.queryByRole('menuitemradio', { name: 'Default' })).not.toBeInTheDocument();
    expect(screen.queryByRole('menuitemradio', { name: 'Camera' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('menuitemradio', { name: 'MacBook Pro Microphone' }));
    expect(readDictationViewer()).toMatchObject({
      deviceId: 'mic-1',
      deviceLabel: 'MacBook Pro Microphone',
    });
  });

  it('tests the microphone for 5 s with a level meter, sends nothing, and lets the device go', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    await renderSection();
    const microphone = screen.getByTestId('speech-microphone');
    await user.click(within(microphone).getByRole('button', { name: copy.testMicrophone }));
    await waitFor(() => expect(capture.options).not.toBeNull());
    act(() => capture.options!.onChunk(new Int16Array(1600), { rms: 0.1, peak: 0.3 }));
    expect(within(microphone).getByTestId('speech-mic-meter')).toHaveAttribute(
      'aria-valuenow',
      String(meterPercent(0.1))
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(MIC_TEST_MS);
    });
    expect(capture.cancel).toHaveBeenCalled();
    expect(within(microphone).getByRole('status')).toHaveTextContent(copy.heard);
    // Nothing was sent: no model route, and no read beyond the one the section made on opening.
    for (const call of Object.values(modelsApi)) expect(call).not.toHaveBeenCalled();
    expect(statusApi.status).toHaveBeenCalledTimes(1);
  });

  it('says so when the test heard nothing, and words a refused microphone', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    await renderSection();
    const microphone = screen.getByTestId('speech-microphone');
    await user.click(within(microphone).getByRole('button', { name: copy.testMicrophone }));
    await waitFor(() => expect(capture.options).not.toBeNull());
    await act(async () => {
      await vi.advanceTimersByTimeAsync(MIC_TEST_MS);
    });
    expect(within(microphone).getByRole('status')).toHaveTextContent(
      'No audio detected. Check that your microphone is not muted.'
    );

    capture.fail = Object.assign(new Error('denied'), { name: 'NotAllowedError' });
    (window.electron.dictationMicStatus as ReturnType<typeof vi.fn>).mockResolvedValue('denied');
    await user.click(within(microphone).getByRole('button', { name: copy.testMicrophone }));
    expect(await within(microphone).findByRole('alert')).toHaveTextContent(
      'Microphone access is off for Biorouter. Turn it on in System Settings > Privacy & Security > Microphone, then restart Biorouter.'
    );
    await user.click(within(microphone).getByRole('button', { name: 'Open settings' }));
    expect(window.electron.dictationOpenMicSettings).toHaveBeenCalled();
  });

  it('stops a test when Settings closes, so the microphone light goes off', async () => {
    const user = userEvent.setup();
    const view = await renderSection();
    await user.click(screen.getByRole('button', { name: copy.testMicrophone }));
    await waitFor(() => expect(capture.options).not.toBeNull());
    view.unmount();
    expect(capture.cancel).toHaveBeenCalled();
  });

  it('runs Test speed and shows the measured factor in MSG-BENCH', async () => {
    const user = userEvent.setup();
    serve(
      status({
        models: [model(TURBO, { installed: true, location: 'user' }), model(SMALL)],
        active_model: TURBO,
      })
    );
    await renderSection();
    const speed = screen.getByTestId('speech-speed');
    await user.click(within(speed).getByRole('button', { name: copy.testSpeed }));
    expect(modelsApi.bench).toHaveBeenCalled();
    expect(await within(speed).findByRole('status')).toHaveTextContent(
      'Whisper large-v3-turbo (q5_0) on Metal, 8 threads: 5.5 s of speech in 0.28 s (real time factor 0.05, recommended).'
    );
  });

  it('shows the time of the model in use only, and drops the old line while a new run is in progress', async () => {
    const user = userEvent.setup();
    serve(status({ models: both(), active_model: TURBO }));
    await renderSection();
    const speed = screen.getByTestId('speech-speed');
    await user.click(within(speed).getByRole('button', { name: copy.testSpeed }));
    expect(await within(speed).findByRole('status')).toHaveTextContent(
      'Whisper large-v3-turbo (q5_0) on Metal'
    );

    // Use small.en: turbo's time is not the time of the model in use.
    current = status({ models: both(), active_model: SMALL });
    await user.click(
      within(row(SMALL)).getByRole('button', { name: 'Use Whisper small.en (q8_0)' })
    );
    await waitFor(() => expect(within(speed).queryByRole('status')).not.toBeInTheDocument());

    // A run in progress shows no earlier line above Testing….
    let answer: (
      value: DictationResult<{ model: string; rtf: number; elapsed_ms: number }>
    ) => void = () => undefined;
    (modelsApi.bench as ReturnType<typeof vi.fn>)
      .mockResolvedValueOnce(ok({ model: SMALL, rtf: 90 / 5500, elapsed_ms: 90 }))
      .mockImplementationOnce(() => new Promise((done) => (answer = done)));
    await user.click(within(speed).getByRole('button', { name: copy.testSpeed }));
    expect(await within(speed).findByRole('status')).toHaveTextContent(
      'Whisper small.en (q8_0) on Metal, 8 threads: 5.5 s of speech in 0.09 s'
    );
    await user.click(within(speed).getByRole('button', { name: copy.testSpeed }));
    expect(within(speed).getByRole('button', { name: copy.testing })).toBeDisabled();
    expect(within(speed).queryByRole('status')).not.toBeInTheDocument();
    await act(async () => answer(ok({ model: SMALL, rtf: 80 / 5500, elapsed_ms: 80 })));
    expect(await within(speed).findByRole('status')).toHaveTextContent('in 0.08 s');

    // small.en removed and turbo in use again: turbo's own time comes back, small.en's does not.
    current = status({ models: [both()[0], model(SMALL)], active_model: TURBO });
    await act(async () => {
      await removeSpeechModel(SMALL);
    });
    expect(await within(speed).findByRole('status')).toHaveTextContent(
      'Whisper large-v3-turbo (q5_0) on Metal, 8 threads: 5.5 s of speech in 0.28 s'
    );
  });

  it('holds Test speed until a model is in use', async () => {
    await renderSection();
    expect(screen.getByRole('button', { name: copy.testSpeed })).toBeDisabled();
  });

  it('holds Test speed while a dictation in this window runs, so a bench never sits on its path', async () => {
    const user = userEvent.setup();
    serve(
      status({
        models: [model(TURBO, { installed: true, location: 'user' }), model(SMALL)],
        active_model: TURBO,
      })
    );
    await renderSection();
    const button = within(screen.getByTestId('speech-speed')).getByRole('button', {
      name: copy.testSpeed,
    });
    expect(button).toBeEnabled();
    setDictating(true);
    expect(button).toBeDisabled();
    // The store refuses it too, whoever asks.
    await act(async () => {
      await testDictationSpeed();
    });
    expect(modelsApi.bench).not.toHaveBeenCalled();
    setDictating(false);
    expect(button).toBeEnabled();
    await user.click(button);
    expect(modelsApi.bench).toHaveBeenCalledTimes(1);
  });

  it('gives the section and its rows their help from the message catalog', async () => {
    await renderSection();
    for (const [label, id] of [
      [copy.section, 'MSG-SETTINGS-HELP'],
      [copy.folder, 'MSG-FOLDER-HELP'],
      [copy.language, 'MSG-LANGUAGE-HELP'],
      [copy.microphone, 'MSG-MIC-HELP'],
      [copy.speed, 'MSG-SPEED-HELP'],
    ] as const) {
      expect(
        screen.getByRole('button', { name: `About ${label}` }),
        label
      ).toHaveAccessibleDescription(DICTATION_MESSAGES[id]);
    }
  });
});

describe('Suggest words from my messages', () => {
  const learnSwitch = () =>
    screen.findByRole('switch', { name: DICTIONARY_LABELS.agentSettings.learnFromChats });

  it('sits with the dictionary rows at the section’s end, off, with its catalog help', async () => {
    await renderSection();
    const toggle = await learnSwitch();
    expect(DICTIONARY_LABELS.agentSettings.learnFromChats).toBe('Suggest words from my messages');
    expect(toggle).not.toBeChecked();
    expect(toggle).toBeEnabled();
    // The dictionary's rows are one group after Speed, headed by the Dictionary row
    // (`DictionarySettingsRows.test.tsx` has the group's own tests).
    const group = screen.getByTestId('settings-dictionary');
    expect(group.firstElementChild).toBe(screen.getByTestId('speech-dictionary'));
    expect(group).toContainElement(screen.getByTestId('speech-learn-from-chats'));
    expect(screen.getByTestId('speech-speed').nextElementSibling).toBe(group);
    expect(
      screen.getByRole('button', { name: 'About Suggest words from my messages' })
    ).toHaveAccessibleDescription(DICTIONARY_MESSAGES['MSG-LEARN-FROM-CHATS-HELP']);
  });

  it('leaves the capability to the first install’s choice beside Install, so it has one control', async () => {
    await renderSection();
    await learnSwitch();
    expect(screen.getByTestId('speech-suggest-from-chats')).toBeInTheDocument();
    expect(screen.queryByRole('switch', { name: DICTATION_ACTIONS.suggestFromChats })).toBeNull();
  });

  it('offers the capability as a switch once a model is in use and the choice is made', async () => {
    serve(status({ models: both(), active_model: TURBO }));
    activation.showChoice = false;
    try {
      await renderSection();
      await learnSwitch();
      expect(screen.queryByTestId('speech-suggest-from-chats')).toBeNull();
      expect(
        screen.getByRole('switch', { name: DICTATION_ACTIONS.suggestFromChats })
      ).toBeInTheDocument();
    } finally {
      activation.showChoice = true;
    }
  });

  it('turns on through the Dictionary page’s own settings write, so both views agree', async () => {
    const user = userEvent.setup();
    await renderSection();
    const toggle = await learnSwitch();
    dictionaryApi.changeDictionarySettings.mockResolvedValue(
      answer(200, settings({ learn_from_chats: true }))
    );
    dictionaryApi.getDictionarySettings.mockResolvedValue(
      answer(200, settings({ learn_from_chats: true }))
    );
    await user.click(toggle);
    await waitFor(() =>
      expect(dictionaryApi.changeDictionarySettings).toHaveBeenCalledWith(
        expect.objectContaining({ body: { learn_from_chats: true } })
      )
    );
    await waitFor(() => expect(toggle).toBeChecked());
  });

  it('cannot be turned on without raise authority, and says why before the click', async () => {
    const user = userEvent.setup();
    dictionaryApi.getDictionarySettings.mockResolvedValue(
      answer(
        200,
        settings({
          authority: {
            ...settings().authority,
            raise_settings: {
              allowed: false,
              reason:
                'Do this on the server: `biorouter dictionary settings <option>` (as the service user).',
            },
          },
        })
      )
    );
    await renderSection();
    const toggle = await learnSwitch();
    await waitFor(() => expect(toggle).toBeDisabled());
    expect(screen.getByTestId('speech-learn-from-chats')).toHaveTextContent(
      'Do this on the server: `biorouter dictionary settings --learn-from-chats on` (as the service user).'
    );
    await user.click(toggle);
    expect(dictionaryApi.changeDictionarySettings).not.toHaveBeenCalled();
  });

  it('turns off without raise authority', async () => {
    const user = userEvent.setup();
    dictionaryApi.getDictionarySettings.mockResolvedValue(
      answer(
        200,
        settings({
          learn_from_chats: true,
          authority: {
            ...settings().authority,
            raise_settings: { allowed: false, reason: 'Use the host command.' },
          },
        })
      )
    );
    await renderSection();
    const toggle = await learnSwitch();
    await waitFor(() => expect(toggle).toBeChecked());
    expect(toggle).toBeEnabled();
    await user.click(toggle);
    await waitFor(() =>
      expect(dictionaryApi.changeDictionarySettings).toHaveBeenCalledWith(
        expect.objectContaining({ body: { learn_from_chats: false } })
      )
    );
  });

  it('is absent, and reads nothing, where managed policy turns the dictionary off', async () => {
    serve(
      status({
        policy: { ...status().policy, managed: true, dictionary: { allowed: false, reason: null } },
      })
    );
    await renderSection();
    expect(screen.queryByTestId('speech-learn-from-chats')).toBeNull();
    expect(dictionaryApi.getDictionarySettings).not.toHaveBeenCalled();
  });
});

/**
 * The dictation history's rows (DD-96) end the section, after the dictionary's
 * (`DictationHistorySettingsRows.test.tsx` has the group's own tests).
 */
describe('Dictation history', () => {
  it('ends the section after the dictionary rows, where the deep link lands', async () => {
    await renderSection();
    const keep = await screen.findByRole('switch', {
      name: DICTIONARY_LABELS.historySettings.keep,
    });
    expect(keep).toHaveAttribute('aria-checked', 'true');
    const group = screen.getByTestId('settings-dictation-history');
    expect(group).toHaveAttribute('id', SETTINGS_GROUP_IDS.dictationHistory);
    expect(screen.getByTestId('settings-dictionary').nextElementSibling).toBe(group);
    expect(
      screen.getByRole('switch', { name: DICTIONARY_LABELS.historySettings.publicByDefault })
    ).toHaveAttribute('aria-checked', 'false');
  });

  it('is absent, and reads nothing, where managed policy turns the history off', async () => {
    serve(status({ policy: withHistoryPolicy({ allowed: false, reason: null }) }));
    await renderSection();
    await screen.findByTestId('settings-dictionary');
    expect(screen.queryByTestId('settings-dictation-history')).toBeNull();
    expect(dictionaryApi.getDictationHistorySettings).not.toHaveBeenCalled();
  });
});

describe('S17 keyed external backend', () => {
  it('explains the missing User Action Key before offering Install', async () => {
    desktop({ local: false });
    serve(
      status({
        install: { allowed: false, reason: DICTATION_MESSAGES['MSG-INSTALL-AGENT'] },
        host: 'lab.example',
      })
    );
    await renderSection();
    expect(screen.getByTestId('remote-no-key')).toHaveTextContent('lab.example');
    expect(screen.queryByRole('button', { name: /^Install / })).toBeNull();
  });
});

/**
 * **Dictate into other apps** (S18, PR-28) applies now, so it is the row's right-hand switch
 * (design.md 9.7), like **Use external server**. The first turn-on still asks through the
 * native message box, and the switch stays off until that question is answered yes.
 */
describe('Dictate into other apps', () => {
  type Anywhere = {
    enabled: boolean;
    shortcut: string | null;
    disclosureShown: boolean;
    tray: boolean;
    gnomeWayland: boolean;
    captureAllowed: boolean;
    capturePolicyReason: 'MSG-POLICY' | 'MSG-POLICY-CAPTURE';
  };
  const anywhere = (overrides: Partial<Anywhere> = {}): Anywhere => ({
    enabled: false,
    shortcut: null,
    disclosureShown: false,
    tray: true,
    gnomeWayland: false,
    captureAllowed: true,
    capturePolicyReason: 'MSG-POLICY',
    ...overrides,
  });

  function bridge(initial: Anywhere, answer = 0) {
    const set = vi.fn(
      async (next: { enabled: boolean; shortcut: string | null; disclosureShown: boolean }) =>
        anywhere({ ...initial, ...next })
    );
    const showMessageBox = vi.fn(async () => ({ response: answer }));
    Object.assign((window as unknown as { electron: object }).electron, {
      dictationAnywhereGet: vi.fn(async () => initial),
      dictationAnywhereSet: set,
      showMessageBox,
    });
    return { set, showMessageBox };
  }

  beforeEach(() => {
    serve(status({ models: both(), active_model: TURBO }));
  });

  // The privacy line is the section's first line; the keyboard rows and this switch follow it.
  it('sits below the section privacy line, as the keyboard row does', async () => {
    Object.assign(window.electron, { platform: 'win32' });
    bridge(anywhere());
    await renderSection();
    const privacy = screen.getByTestId('speech-privacy-line');
    const control = await screen.findByRole('switch', {
      name: DICTATION_ACTIONS.dictateIntoOtherApps,
    });
    const chord = screen.getByTestId('dictation-chord-row');
    const follows = (node: Node) =>
      Boolean(privacy.compareDocumentPosition(node) & Node.DOCUMENT_POSITION_FOLLOWING);
    expect(follows(control)).toBe(true);
    expect(follows(chord)).toBe(true);
  });

  it('is a switch named by its row, not a checkbox', async () => {
    bridge(anywhere());
    await renderSection();
    const control = await screen.findByRole('switch', {
      name: DICTATION_ACTIONS.dictateIntoOtherApps,
    });
    expect(control).toHaveAttribute('aria-checked', 'false');
    expect(control).toBeEnabled();
    expect(
      screen.queryByRole('checkbox', { name: DICTATION_ACTIONS.dictateIntoOtherApps })
    ).toBeNull();
  });

  it('asks through the native message box the first time, then turns on', async () => {
    const { set, showMessageBox } = bridge(anywhere());
    const user = userEvent.setup();
    await renderSection();
    const control = await screen.findByRole('switch', {
      name: DICTATION_ACTIONS.dictateIntoOtherApps,
    });
    await user.click(control);
    expect(showMessageBox).toHaveBeenCalledWith(
      expect.objectContaining({
        title: DICTATION_ACTIONS.dictateIntoOtherApps,
        message: DICTATION_MESSAGES['MSG-CLIPBOARD-EXPLAIN'],
      })
    );
    await waitFor(() =>
      expect(set).toHaveBeenCalledWith({ enabled: true, shortcut: null, disclosureShown: true })
    );
    await waitFor(() => expect(control).toHaveAttribute('aria-checked', 'true'));
  });

  it('tells the window to report its settings when the switch changes', async () => {
    bridge(anywhere({ disclosureShown: true }));
    const user = userEvent.setup();
    await renderSection();
    const control = await screen.findByRole('switch', {
      name: DICTATION_ACTIONS.dictateIntoOtherApps,
    });
    const changed = vi.fn();
    window.addEventListener(WINDOW_SETTING_CHANGED_EVENT, changed);
    try {
      await user.click(control);
      await waitFor(() => expect(control).toHaveAttribute('aria-checked', 'true'));
      expect(changed).toHaveBeenCalledTimes(1);
    } finally {
      window.removeEventListener(WINDOW_SETTING_CHANGED_EVENT, changed);
    }
  });

  it('stays off when the first question is cancelled', async () => {
    const { set, showMessageBox } = bridge(anywhere(), 1);
    const user = userEvent.setup();
    await renderSection();
    const control = await screen.findByRole('switch', {
      name: DICTATION_ACTIONS.dictateIntoOtherApps,
    });
    await user.click(control);
    await waitFor(() => expect(showMessageBox).toHaveBeenCalled());
    expect(set).not.toHaveBeenCalled();
    expect(control).toHaveAttribute('aria-checked', 'false');
  });

  it('turns on without asking again once the question was answered, and turns off', async () => {
    const { set, showMessageBox } = bridge(anywhere({ disclosureShown: true }));
    const user = userEvent.setup();
    await renderSection();
    const control = await screen.findByRole('switch', {
      name: DICTATION_ACTIONS.dictateIntoOtherApps,
    });
    await user.click(control);
    await waitFor(() => expect(control).toHaveAttribute('aria-checked', 'true'));
    expect(showMessageBox).not.toHaveBeenCalled();
    await user.click(control);
    await waitFor(() =>
      expect(set).toHaveBeenLastCalledWith({
        enabled: false,
        shortcut: null,
        disclosureShown: true,
      })
    );
    await waitFor(() => expect(control).toHaveAttribute('aria-checked', 'false'));
  });

  // The shortcut used to be saved only when the menu bar icon was missing, while the field showed
  // the suggestion as grey placeholder text: it read as set and was never registered, so the
  // suggested key did nothing on Windows and Linux.
  it('off macOS, turning on registers the suggested shortcut, and the field shows it as its value', async () => {
    Object.assign(window.electron, { platform: 'win32' });
    const { set } = bridge(anywhere({ disclosureShown: true }));
    const user = userEvent.setup();
    await renderSection();
    await user.click(
      await screen.findByRole('switch', { name: DICTATION_ACTIONS.dictateIntoOtherApps })
    );
    await waitFor(() =>
      expect(set).toHaveBeenCalledWith({
        enabled: true,
        shortcut: 'Ctrl+Shift+F9',
        disclosureShown: true,
      })
    );
    const field = await screen.findByRole('textbox', { name: 'Dictation shortcut' });
    expect(field).toHaveValue('Ctrl+Shift+F9');
    expect(screen.queryByText(TYPES_CHARACTERS)).toBeNull();
  });

  // The key suggested before this one. On a German or a French keyboard it types a character.
  it('off macOS, says so beside a key that also types a character, and saves it all the same', async () => {
    Object.assign(window.electron, { platform: 'win32' });
    const saved = 'CommandOrControl+Alt+Shift+D';
    const { set } = bridge(anywhere({ enabled: true, disclosureShown: true, shortcut: saved }));
    const user = userEvent.setup();
    await renderSection();
    const field = await screen.findByRole('textbox', { name: 'Dictation shortcut' });
    expect(field).toHaveValue(saved);
    expect(screen.getByText(TYPES_CHARACTERS)).toBeInTheDocument();

    await user.clear(field);
    expect(screen.queryByText(TYPES_CHARACTERS)).toBeNull();
    await user.type(field, 'Ctrl+Alt+E');
    expect(screen.getByText(TYPES_CHARACTERS)).toBeInTheDocument();
    await user.tab();
    await waitFor(() =>
      expect(set).toHaveBeenLastCalledWith({
        enabled: true,
        shortcut: 'Ctrl+Alt+E',
        disclosureShown: true,
      })
    );
  });

  it('on a Mac no key is warned about: Control and Option type nothing together', async () => {
    bridge(anywhere({ enabled: true, disclosureShown: true, shortcut: 'Ctrl+Alt+E' }));
    await renderSection();
    await screen.findByRole('textbox', { name: 'Dictation shortcut' });
    expect(screen.queryByText(TYPES_CHARACTERS)).toBeNull();
  });

  it('an empty shortcut field says None rather than showing a shortcut that is not set', async () => {
    bridge(anywhere({ enabled: true, disclosureShown: true }));
    await renderSection();
    const field = await screen.findByRole('textbox', { name: 'Dictation shortcut' });
    expect(field).toHaveValue('');
    expect(field).toHaveAttribute('placeholder', 'None');
  });

  it('is disabled while no speech model is ready', async () => {
    serve(status());
    bridge(anywhere());
    await renderSection();
    expect(
      await screen.findByRole('switch', { name: DICTATION_ACTIONS.dictateIntoOtherApps })
    ).toBeDisabled();
  });

  /** DD-97: where the text goes, for fn in other apps and the shortcut alike. */
  describe('Type into the app you are using', () => {
    function insertBridge(view: { supported: boolean; enabled: boolean; allowed: boolean }) {
      const get = vi.fn(async () => view);
      const openSettings = vi.fn(async () => undefined);
      Object.assign((window as unknown as { electron: object }).electron, {
        dictationInsertGet: get,
        dictationInsertSet: vi.fn(async (enabled: boolean) => ({ ...view, enabled })),
        dictationInsertOpenSettings: openSettings,
      });
      return { get, openSettings };
    }

    it('shows under Dictate into other apps while it is on, after the shortcut', async () => {
      bridge(anywhere({ enabled: true, disclosureShown: true }));
      const { openSettings } = insertBridge({ supported: true, enabled: true, allowed: true });
      await renderSection();
      const control = await screen.findByRole('switch', {
        name: DICTATION_ACTIONS.typeIntoFrontApp,
      });
      expect(control).toHaveAttribute('aria-checked', 'true');
      const shortcut = screen.getByRole('textbox', { name: 'Dictation shortcut' });
      expect(
        Boolean(shortcut.compareDocumentPosition(control) & Node.DOCUMENT_POSITION_FOLLOWING)
      ).toBe(true);
      expect(screen.queryByTestId('dictation-insert-permission')).toBeNull();
      expect(openSettings).not.toHaveBeenCalled();
    });

    it('asks for Accessibility with its one button while macOS does not allow it', async () => {
      bridge(anywhere({ enabled: true, disclosureShown: true }));
      const { openSettings } = insertBridge({ supported: true, enabled: true, allowed: false });
      const user = userEvent.setup();
      await renderSection();
      const note = await screen.findByTestId('dictation-insert-permission');
      expect(note).toHaveTextContent(DICTATION_MESSAGES['MSG-INSERT-PERMISSION']);
      expect(openSettings).not.toHaveBeenCalled();
      await user.click(
        within(note).getByRole('button', { name: DICTATION_ACTIONS.openAccessibility })
      );
      expect(openSettings).toHaveBeenCalledTimes(1);
    });

    it('is absent while Dictate into other apps is off, and where main cannot type', async () => {
      bridge(anywhere());
      const { get } = insertBridge({ supported: true, enabled: true, allowed: true });
      const first = await renderSection();
      await screen.findByRole('switch', { name: DICTATION_ACTIONS.dictateIntoOtherApps });
      expect(screen.queryByRole('switch', { name: DICTATION_ACTIONS.typeIntoFrontApp })).toBeNull();
      expect(get).not.toHaveBeenCalled();
      first.unmount();

      bridge(anywhere({ enabled: true, disclosureShown: true }));
      const unsupported = insertBridge({ supported: false, enabled: false, allowed: false });
      await renderSection();
      await screen.findByRole('textbox', { name: 'Dictation shortcut' });
      await waitFor(() => expect(unsupported.get).toHaveBeenCalled());
      expect(screen.queryByTestId('dictation-insert-row')).toBeNull();
    });
  });
});
