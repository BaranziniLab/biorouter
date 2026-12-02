import { toast, ToastOptions } from 'react-toastify';
import { Button } from './components/ui/button';
import { NotificationContent } from './components/alerts/NotificationSurface';
import { startNewSession } from './sessions';
import { useNavigation } from './hooks/useNavigation';
import {
  GroupedExtensionLoadingToast,
  ExtensionLoadingStatus,
} from './components/GroupedExtensionLoadingToast';
import { getInitialWorkingDir } from './utils/workingDir';
import { startChatFailureNotice } from './utils/startChatFailure';
import { launchDependencyDebugSession } from './utils/launchDependencyDebug';
import type { DependencyFailure } from './utils/dependencyDebugPrompt';

export interface ToastServiceOptions {
  silent?: boolean;
  shouldThrow?: boolean;
}

/**
 * One id for the grouped extension toast, deliberately shared across chats: with
 * tabs and splits, four chats can finish loading at once, and four separate
 * toasts reporting the same broken extension would bury the transcript. One id
 * coalesces them into a single, updating report.
 */
const EXTENSION_TOAST_ID = 'extension-loading';

class ToastService {
  private silent: boolean = false;
  private shouldThrow: boolean = false;
  /** Whether the grouped extension toast last raised was reporting a failure. */
  private extensionToastHasErrors: boolean = false;

  // Create a singleton instance
  private static instance: ToastService;

  public static getInstance(): ToastService {
    if (!ToastService.instance) {
      ToastService.instance = new ToastService();
    }
    return ToastService.instance;
  }

  configure(options: ToastServiceOptions = {}): void {
    if (options.silent !== undefined) {
      this.silent = options.silent;
    }

    if (options.shouldThrow !== undefined) {
      this.shouldThrow = options.shouldThrow;
    }
  }

  /** Answers the toast's id, so a caller can take it down again; undefined while silent. */
  error(props: ToastErrorProps): string | number | undefined {
    const id = this.silent ? undefined : toastError(props);

    if (this.shouldThrow) {
      throw new Error(props.msg);
    }
    return id;
  }

  loading({ title, msg }: { title: string; msg: string }): string | number | undefined {
    if (this.silent) {
      return undefined;
    }

    const toastId = toastLoading({ title, msg });

    return toastId;
  }

  /**
   * `toastOptions` overrides the shared defaults for this one toast. The case it
   * exists for is a message that must not be able to expire unread — see the
   * BR-71 chatrecall suggestion, which is shown exactly once per install and so
   * passes `{ autoClose: false }`. Everything else should keep the 3s default.
   */
  success({ title, msg }: { title: string; msg: string }, toastOptions: ToastOptions = {}): void {
    if (this.silent) {
      return;
    }
    toastSuccess({ title, msg, toastOptions });
  }

  dismiss(toastId?: string | number): void {
    if (toastId) toast.dismiss(toastId);
  }

  /**
   * Take down the grouped extension report if it is reporting a FAILURE. Progress is left alone,
   * and so is a clean run, which expires on its own. See `withdrawExtensionFailureToasts`.
   */
  dismissExtensionFailureReport(): void {
    if (this.extensionToastHasErrors && toast.isActive(EXTENSION_TOAST_ID)) {
      toast.dismiss(EXTENSION_TOAST_ID);
    }
  }

  /**
   * Whether the grouped extension toast is still on screen. Lets a caller avoid
   * overwriting a live failure report with a later success — see
   * `showExtensionLoadResults`.
   */
  isExtensionToastActive(): boolean {
    if (this.silent) {
      return false;
    }
    return toast.isActive(EXTENSION_TOAST_ID);
  }

  /**
   * Create a grouped extension loading toast that can be updated as extensions load
   */
  extensionLoading(
    extensions: ExtensionLoadingStatus[],
    totalCount: number,
    isComplete: boolean = false,
    // Built-in capabilities that failed. Carried separately from `extensions`
    // so the toast's ratio stays over the same population the composer's
    // extension menu shows; see `showExtensionLoadResults`.
    builtinFailures: string[] = []
  ): string | number {
    if (this.silent) {
      return 'silent';
    }

    const toastId = EXTENSION_TOAST_ID;

    // Drive react-toastify's own icon + theme (same as toastSuccess/toastError,
    // i.e. the model-change toast) so this toast looks consistent: a spinner
    // while loading, a green check when all loaded, the error theme on failure.
    const hasErrors =
      extensions.some((ext) => ext.status === 'error') || builtinFailures.length > 0;

    // A clean load is not news (vision V2-14, and the toast rule: never notify
    // for something the person did not do). Every caller reports a chat's own
    // extension load, which runs when a chat opens or starts its first turn,
    // and "All extensions loaded" then sat over the docked summary rail for 5s.
    // So nothing is raised for it, and a progress report still on screen is
    // taken down. A failure report is left alone: it has its one announcement
    // to make and a "View details" to keep open.
    if (isComplete && !hasErrors) {
      if (toast.isActive(toastId) && !this.extensionToastHasErrors) toast.dismiss(toastId);
      return toastId;
    }
    this.extensionToastHasErrors = hasErrors;

    const type: 'success' | 'error' | 'default' = !isComplete
      ? 'default'
      : hasErrors
        ? 'error'
        : 'success';
    // Progress and a clean run are FYI; only a failure interrupts. See
    // TOAST_ROLE_POLITE for why the role is never left to the library.
    const role = type === 'error' ? TOAST_ROLE_ASSERTIVE : TOAST_ROLE_POLITE;

    if (toast.isActive(toastId)) {
      // Update existing toast
      toast.update(toastId, {
        render: (
          <GroupedExtensionLoadingToast
            extensions={extensions}
            totalCount={totalCount}
            isComplete={isComplete}
            builtinFailures={builtinFailures}
          />
        ),
        isLoading: !isComplete,
        type,
        role,
        icon: false,
        // A clean run expires like any other confirmation; a FAILURE report
        // persists, because its "View details" action opens a dialog and a 5s
        // timer must not be able to take the toast (and with it the dialog)
        // away mid-read.
        autoClose: isComplete && !hasErrors ? TOAST_AUTO_CLOSE_MS : false,
        closeButton: true,
        closeOnClick: false,
      });
    } else {
      // Create new toast
      toast(
        <GroupedExtensionLoadingToast
          extensions={extensions}
          totalCount={totalCount}
          isComplete={isComplete}
          builtinFailures={builtinFailures}
        />,
        {
          ...commonToastOptions,
          toastId,
          isLoading: !isComplete,
          type,
          role,
          icon: false,
          autoClose: isComplete && !hasErrors ? TOAST_AUTO_CLOSE_MS : false,
          closeButton: true,
          closeOnClick: false, // the toast carries an action; see the tier rules
        }
      );
    }

    return toastId;
  }

  /**
   * Handle errors with consistent logging and toast notifications
   * Consolidates the functionality of the original handleError function
   */
  handleError(title: string, message: string, options: ToastServiceOptions = {}): void {
    this.configure(options);
    this.error({
      title: title,
      msg: message,
      traceback: message,
    });
  }
}

// Export a singleton instance for use throughout the app
export const toastService = ToastService.getInstance();

// Re-export ExtensionLoadingStatus for convenience
export type { ExtensionLoadingStatus };

/**
 * THE TOAST TIER (Astryx §3.7). Three tiers exist and the boundary is enforced
 * here rather than negotiated per call site:
 *
 *   Toast   — title + at most three wrapped lines + at most two quiet actions.
 *             Everything in this file.
 *   Banner  — an in-place notice that must stay put; `NotificationSurface`.
 *   Report  — anything with a list, a disclosure, or per-item actions. It is a
 *             dialog, not a toast; see `GroupedExtensionLoadingToast`, whose
 *             400px collapsible panel is what this tier exists to evict from
 *             the transient layer.
 *
 * The three rules the tier carries, each of which the app used to break:
 *   · ONE dwell time. 5s for everything that expires; errors do not expire, so
 *     a failure cannot vanish before it is read.
 *   · A toast that carries actions is NOT click-to-dismiss — an error toast
 *     used to die if you clicked 2px off its own button.
 *   · DEDUP BY KEY IS POLICY, not the single exception the extension toast used
 *     to be. Identical notifications coalesce instead of stacking N deep.
 */
export const TOAST_AUTO_CLOSE_MS = 5000;

/**
 * WHO A TOAST INTERRUPTS (a11y P2-8, triage T-57). react-toastify gives every
 * toast `role="alert"` unless told otherwise, and `alert` is an ASSERTIVE live
 * region: a screen reader drops whatever it was saying to read it. That is right
 * for a failure and wrong for "@crew_x joined chen-lab", "Saved" or a progress
 * note, which then cut across the user's own reading several times a minute.
 *
 * So the role is chosen by what the toast REPORTS, never left to the library:
 *   · `status` (polite) — confirmations, information and progress. Read at the
 *     next pause, never over the user.
 *   · `alert` (assertive) — failures and warnings, the notices that exist to
 *     interrupt. An error must not wait behind the user's own reading.
 *
 * `toasts.test.tsx` pins every entry point to one of the two.
 */
export const TOAST_ROLE_POLITE = 'status';
export const TOAST_ROLE_ASSERTIVE = 'alert';

const commonToastOptions: ToastOptions = {
  position: 'top-right',
  closeButton: true,
  hideProgressBar: true,
  closeOnClick: true,
  pauseOnHover: true,
  draggable: true,
  // ⚠ **Off, and this is what makes `autoClose` mean anything.**
  // react-toastify defaults `pauseOnFocusLoss` to true, so every dismissal
  // timer stops the moment the window is not frontmost — and a notification
  // the user has already walked away from is exactly the one that most needs
  // to expire. The observed result was a stack of toasts still sitting there
  // minutes later, which reads as "these need dismissing" rather than "these
  // were FYI". `pauseOnHover` stays on: that one pauses because the user is
  // reading it, which is a reason to wait.
  pauseOnFocusLoss: false,
};

/**
 * The dedup key for a content-identical toast. Deliberately NOT applied to
 * `toastLoading`: a loading toast's id is a handle its caller holds to dismiss
 * exactly its own operation, and collapsing two concurrent operations onto one
 * id would let the first to finish dismiss the second's progress.
 */
const dedupeKey = (kind: string, title?: string, msg?: string) =>
  `${kind}:${title ?? ''}:${msg ?? ''}`;

/**
 * WHERE A TOAST BELONGS. Most toasts report something about the whole app (an
 * extension failed to load, an update is ready), and those stay until they are
 * read — errors never expire. A few report something about the screen the
 * person is on: a model switch in this chat was refused, this chat could not be
 * diverged, this composer's message was not sent. Those are raised with
 * `scope: 'screen'` and dismissed when the person leaves that screen
 * (`dismissScreenToasts`, called by App on every navigation).
 *
 * Without this, "errors persist" also meant "errors follow you": a "Diverge
 * failed" from one chat sat for minutes over the Crew details pane's primary
 * buttons on another screen (W2-PRV-16), because nothing ever dismissed it but
 * its own ×.
 */
export type ToastScope = 'app' | 'screen';

const screenToastIds = new Set<string | number>();

function remember(scope: ToastScope | undefined, id: string | number): string | number {
  if (scope === 'screen') screenToastIds.add(id);
  return id;
}

/** Dismiss every toast raised with `scope: 'screen'`. App calls it on navigation. */
export function dismissScreenToasts(): void {
  for (const id of screenToastIds) toast.dismiss(id);
  screenToastIds.clear();
}

type ToastSuccessProps = { title?: string; msg?: string; toastOptions?: ToastOptions };

type ToastWarningProps = ToastSuccessProps & {
  /** See {@link ToastScope}. Defaults to `'app'`. */
  scope?: ToastScope;
  /**
   * Clamp the body to three lines, as every toast does by default. A warning
   * whose whole point is its sentence (a refused send saying where the message
   * went) passes `false`, or the reader is left with "Your…".
   */
  clampMessage?: boolean;
  /**
   * One thing the person can do about the warning. The toast then stays until
   * it is answered or closed: a question that expires unread was never asked,
   * and a click that misses the button must not take the button away. The
   * button closes the toast and then runs `onClick`.
   */
  action?: { label: string; onClick: () => void | Promise<void> };
};

export function toastSuccess({ title, msg, toastOptions = {} }: ToastSuccessProps) {
  return toast.success(
    // title AND msg render independently — a message with no title is no longer dropped.
    <NotificationContent status="success" title={title} message={msg} clampMessage />,
    {
      ...commonToastOptions,
      icon: false,
      role: TOAST_ROLE_POLITE,
      autoClose: TOAST_AUTO_CLOSE_MS,
      toastId: dedupeKey('success', title, msg),
      ...toastOptions,
    }
  );
}

export function toastInfo({ title, msg, toastOptions = {} }: ToastSuccessProps) {
  return toast.info(
    <NotificationContent status="info" title={title} message={msg} clampMessage />,
    {
      ...commonToastOptions,
      icon: false,
      role: TOAST_ROLE_POLITE,
      autoClose: TOAST_AUTO_CLOSE_MS,
      toastId: dedupeKey('info', title, msg),
      ...toastOptions,
    }
  );
}

export function toastWarning({
  title,
  msg,
  toastOptions = {},
  scope,
  clampMessage = true,
  action,
}: ToastWarningProps) {
  const toastId = toastOptions.toastId ?? dedupeKey('warning', title, msg);
  return remember(
    scope,
    toast.warning(
      <NotificationContent
        status="warning"
        title={title}
        message={msg}
        clampMessage={clampMessage}
        actions={
          action ? (
            <Button
              size="sm"
              variant="secondary"
              onClick={() => {
                toast.dismiss(toastId);
                void action.onClick();
              }}
            >
              {action.label}
            </Button>
          ) : undefined
        }
      />,
      {
        ...commonToastOptions,
        icon: false,
        role: TOAST_ROLE_ASSERTIVE,
        autoClose: action ? false : TOAST_AUTO_CLOSE_MS,
        ...(action ? { closeOnClick: false } : {}),
        ...toastOptions,
        toastId,
      }
    )
  );
}

type ToastErrorProps = {
  title: string;
  msg: string;
  traceback?: string;
  recoverHints?: string;
  /**
   * An install or prerequisite failure. Adds "Debug with Biorouter", which opens
   * a NEW window briefed with the failure and this machine's environment.
   *
   * Distinct from `recoverHints` on purpose: that one hands a hint to the CURRENT
   * view via `startNewSession`, which is right for an extension that failed to
   * load in the chat you are looking at. A failed install is usually background
   * work interrupting something else, so it gets its own window instead of
   * replacing what the user was doing.
   */
  debugFailure?: Omit<DependencyFailure, 'environment' | 'error'>;
  /**
   * Narrows the dedup key to one subject: content-identical failures about two
   * DIFFERENT subjects are then two toasts, while the same failure about the
   * same subject still coalesces.
   *
   * For a caller that retracts its own report by the returned id. Without a
   * scope, two subjects that fail with the same sentence share one toast, and
   * the first subject whose failure is overturned dismisses the other's report
   * too — defect D3a's second round, where one chat's successful declassify
   * took away another chat's "The chat store was busy".
   */
  dedupeScope?: string;
  /** See {@link ToastScope}. Defaults to `'app'`, which persists until dismissed. */
  scope?: ToastScope;
};

function ToastErrorContent({
  title,
  msg,
  traceback,
  recoverHints,
  debugFailure,
}: Omit<ToastErrorProps, 'setView'>) {
  const setView = useNavigation();
  const showRecovery = recoverHints && setView;

  const handleCopyError = async () => {
    if (traceback) {
      try {
        await navigator.clipboard.writeText(traceback);
      } catch (error) {
        console.error('Failed to copy error:', error);
      }
    }
  };

  // Actions sit BELOW the message in the shared primitive's action row, so they
  // can never crowd or slide under the close ×.
  const actions =
    showRecovery || traceback || debugFailure ? (
      <>
        {debugFailure && (
          <Button
            size="sm"
            variant="secondary"
            onClick={() => void launchDependencyDebugSession({ ...debugFailure, error: msg })}
          >
            Debug with Biorouter
          </Button>
        )}
        {showRecovery && (
          <Button
            size="sm"
            variant="secondary"
            onClick={() =>
              void startNewSession(getInitialWorkingDir(), recoverHints, setView).catch((error) =>
                toastError(startChatFailureNotice(error, { kept: false }))
              )
            }
          >
            Ask Biorouter
          </Button>
        )}
        {traceback && (
          <Button size="sm" variant="secondary" onClick={handleCopyError}>
            Copy error
          </Button>
        )}
      </>
    ) : undefined;

  return (
    <NotificationContent
      status="error"
      title={title}
      message={msg}
      clampMessage
      actions={actions}
    />
  );
}

export function toastError({
  title,
  msg,
  traceback,
  recoverHints,
  debugFailure,
  dedupeScope,
  scope,
}: ToastErrorProps) {
  // An error toast carries actions whenever there is something to copy or a
  // recovery path to offer — and a toast with actions is not click-to-dismiss,
  // because the click that misses the button must not destroy the button.
  const hasActions = Boolean(traceback || recoverHints || debugFailure);
  return remember(
    scope,
    toast.error(
      <ToastErrorContent
        title={title}
        msg={msg}
        traceback={traceback}
        recoverHints={recoverHints}
        debugFailure={debugFailure}
      />,
      {
        ...commonToastOptions,
        icon: false,
        role: TOAST_ROLE_ASSERTIVE,
        // Errors persist. A failure that expires unread is a failure that was
        // never reported.
        autoClose: false,
        closeOnClick: !hasActions,
        toastId: dedupeKey(
          dedupeScope === undefined ? 'error' : `error[${dedupeScope}]`,
          title,
          msg
        ),
      }
    )
  );
}

type ToastLoadingProps = {
  title?: string;
  msg?: string;
  toastOptions?: ToastOptions;
};

export function toastLoading({ title, msg, toastOptions }: ToastLoadingProps) {
  return toast.loading(
    <NotificationContent status="loading" title={title} message={msg} clampMessage />,
    {
      ...commonToastOptions,
      icon: false,
      role: TOAST_ROLE_POLITE,
      autoClose: false,
      ...toastOptions,
    }
  );
}
