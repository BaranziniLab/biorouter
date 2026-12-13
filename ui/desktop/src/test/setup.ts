import '@testing-library/jest-dom';
import { vi, afterEach, afterAll, expect } from 'vitest';
import { cleanup, configure } from '@testing-library/react';
import { ASYNC_UTIL_TIMEOUT_MS, TEST_TIMEOUT_MS, MIN_TIMEOUT_HEADROOM } from './timeouts';
import { assertNoUnexpectedNetworkAttempts, installOfflineFetch } from './networkGuard';
import { waitForQueuedZeroDelayTimers } from './queuedTimers';
import { client } from '../api/client.gen';
import { resetComposerQueuesForTests } from '../utils/composerQueues';
import { resetLastKnownForTests } from '../components/settings/lastKnown';
import { resetSharedCodingAgentStatusForTests } from '../components/onboarding/sharedCodingAgentStatus';

// This is the standard setup to ensure that React Testing Library's
// automatic cleanup runs after each test.
//
// The network check is in this SAME callback, deliberately, rather than its own
// `afterEach`. vitest runs `afterEach` hooks in reverse registration order, so a
// separate hook could not be ordered after `cleanup()` from here — and it has to
// be after it, because unmounting is what flushes the passive effects that make
// these calls. See src/test/networkGuard.ts.
//
// The composer-queue reset is here for the same ordering reason. A composer that
// unmounts PARKS its queue in a module-scope map (utils/composerQueues.ts) so the
// message survives a tab switch, and the next composer mounted for that chat id
// claims and sends it. Unmounting happens in `cleanup()`, so the reset has to
// follow it: a reset before cleanup would be refilled by the park. Without it, a
// message queued in one test was sent by the next test that reused the chat id
// (ChatInput.splitPaneSend.test.tsx, red on main at 2ce70fc5 once #313's test and
// #315's parking met).
afterEach(() => {
  cleanup();
  resetComposerQueuesForTests();
  // Settings' controls start from the last answer this window heard (settings/lastKnown.ts), so
  // one test's answer must not be the next test's first paint.
  resetLastKnownForTests();
  // A surface's mount reads a recent shared coding-agent status
  // (`onboarding/codingAgentControls.tsx`), so one test's probe must not answer the next.
  resetSharedCodingAgentStatusForTests();
  assertNoUnexpectedNetworkAttempts(expect.getState().testPath);
});

// A request whose promise settles after the last test's `afterEach` — the late
// resolution that started this — is recorded with nothing left to report it.
// This is where it surfaces.
//
// The wait comes FIRST, before that check, and is load-bearing: it lets the
// zero-delay timers the file's last unmounts queued run while jsdom is still
// installed. Radix FocusScope (every Dialog, Sheet, Popover, Select and
// DropdownMenu) restores focus from a real `setTimeout(…, 0)` queued when it
// unmounts, and on CI (run 35464728334, job 105954881938) one queued by the last
// test's `cleanup()` ran after vitest's jsdom teardown had put Node's
// `CustomEvent` back, so jsdom's `dispatchEvent` threw — `534 passed`, `Errors 1
// error`, exit 1, from BottomMenuExtensionSelection.privacy.test.tsx. 60 of the
// 527 jsdom spec files end in that state (measured 2026-09-21), and 16 of those
// 60 call `cleanup()` from their own `afterEach` (which runs before this
// file's), so it is fixed here, once, and not per spec. It resolves from a timer
// queued behind those in Node's FIFO timer list, so it is ordered after them
// rather than timed. Swapping it for `setImmediate` or a microtask reopens the
// race: both can run before a 1 ms timer that is already queued.
//
// This is the file's last HOOK — vitest runs after-hooks in reverse
// registration order and this file registers before the spec is imported — but
// not its last code: a function RETURNED from a root-level `beforeAll`, a
// file-scoped `test.extend` fixture's teardown and, once the file has finished,
// a worker-scoped fixture's teardown all run after it, and a timer they queue is
// not covered (no spec does any of the three today). Nor is a timer longer than
// 1 ms. Because every file runs in a child process of its own, such a timer can
// fire only within that child's lifetime — which ends when the pool, once the
// child has answered "stopped", sends it SIGTERM (SIGKILL 500 ms later if it
// survives) — and never in a later file. That holds only while vitest keeps one
// worker per file, which ./vitestIsolation.test.ts pins. ./queuedTimers.ts has
// the measurements, the mechanism and both gaps.
afterAll(async () => {
  await waitForQueuedZeroDelayTimers();
  assertNoUnexpectedNetworkAttempts(expect.getState().testPath);
});

// Keep routine application logging quiet. Warnings and errors stay connected to
// the test runner so unexpected diagnostics cannot pass invisibly; tests that
// deliberately exercise one must install a local spy.
global.console = {
  ...console,
  log: vi.fn(),
};

// Mock window.navigator.clipboard for copy functionality tests
Object.assign(navigator, {
  clipboard: {
    writeText: vi.fn(() => Promise.resolve()),
  },
});

// JSDOM in this version doesn't provide a usable Storage; install a minimal
// in-memory localStorage so modules that touch it can be unit-tested.
class MemoryStorage implements Storage {
  private store = new Map<string, string>();
  get length() {
    return this.store.size;
  }
  clear(): void {
    this.store.clear();
  }
  getItem(key: string): string | null {
    return this.store.has(key) ? (this.store.get(key) as string) : null;
  }
  key(index: number): string | null {
    return Array.from(this.store.keys())[index] ?? null;
  }
  removeItem(key: string): void {
    this.store.delete(key);
  }
  setItem(key: string, value: string): void {
    this.store.set(key, String(value));
  }
}
const memoryLocal = new MemoryStorage();
Object.defineProperty(globalThis, 'localStorage', {
  value: memoryLocal,
  writable: true,
});

/**
 * Testing Library's async helpers (`findBy*`, `waitFor`) time out on their OWN
 * `asyncUtilTimeout`, which is INDEPENDENT of vitest's `testTimeout`. Both
 * numbers, and the invariant between them, live in ./timeouts.ts — read that
 * file before changing either.
 */
configure({ asyncUtilTimeout: ASYNC_UTIL_TIMEOUT_MS });

// The invariant, enforced rather than documented. If a wait can outlive its
// test, vitest kills the test first and Testing Library's far more useful error
// ("Unable to find an element with the text: …") is never thrown. That is the
// exact collision this repo shipped, and it read as flakiness for weeks.
if (ASYNC_UTIL_TIMEOUT_MS * MIN_TIMEOUT_HEADROOM > TEST_TIMEOUT_MS) {
  throw new Error(
    `Test timeout misconfiguration: asyncUtilTimeout (${ASYNC_UTIL_TIMEOUT_MS}ms) needs at least ` +
      `${MIN_TIMEOUT_HEADROOM}x headroom under testTimeout (${TEST_TIMEOUT_MS}ms), or a wait that ` +
      `exhausts its budget will be killed before it can report why. See src/test/timeouts.ts.`
  );
}

/**
 * jsdom implements no `matchMedia`, and the app asks for it during render —
 * `useIsMobile` (hooks/use-mobile.ts) and the sidebar hook both call it, and the
 * theme reads `prefers-color-scheme`. Any component that renders a responsive
 * hook, however indirectly, dies with "window.matchMedia is not a function".
 *
 * This belongs here rather than in individual tests: it was being re-stubbed
 * ad hoc per file, so each new test that happened to pull in a responsive hook
 * failed until someone noticed and pasted the stub again. One stub, one place.
 *
 * Defaults to "no match", i.e. desktop width and light preference — the same
 * assumption jsdom's zero-sized layout already implies. A test that needs the
 * other branch should override this locally and say why.
 */
if (typeof window !== 'undefined' && !window.matchMedia) {
  Object.defineProperty(window, 'matchMedia', {
    writable: true,
    value: (query: string): MediaQueryList =>
      ({
        matches: false,
        media: query,
        onchange: null,
        addListener: () => {}, // deprecated, still called by some libs
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }) as unknown as MediaQueryList,
  });
}

/**
 * jsdom implements no `Element.prototype.scrollIntoView`, and several components
 * call it from an effect — `MentionPopover` scrolls its selected row into view
 * on every render, `IngestPanel` brings the summoned paste box up, and
 * `ArtifactViewer`, `ChatTabStrip` and `ExtensionsView` all do the same.
 *
 * ⚠ **It is installed ONCE, for the whole process, and must never be removed
 * per test.** Two specs used to install it in `beforeEach` and DELETE it in
 * `afterEach`, and that is a race the polyfill cannot win, because the effect
 * that needs it does not run inside the test body:
 *
 *   - `scrollIntoView` is called from a PASSIVE effect. React commits a render
 *     in one scheduler callback and flushes that render's passive effects in
 *     the NEXT one, so a render committed by a late async resolution leaves
 *     `commitHookPassiveMountEffects` still queued when the test returns.
 *   - vitest runs `afterEach` hooks in reverse registration order, so a spec's
 *     own `afterEach` runs BEFORE this file's `cleanup()`. The property is
 *     therefore already gone when `cleanup()` unmounts — and unmounting is
 *     precisely what flushes the queued passive effects.
 *
 * The effect then throws `TypeError: … scrollIntoView is not a function` from
 * inside React, which unmounts the tree and fails a test that had already
 * asserted everything it came to assert. The window is a single scheduler turn
 * wide, so it opens on a loaded CI runner and almost never locally — i.e. it
 * reads as flakiness rather than as the deterministic ordering bug it is.
 * Measured with a probe that returns one macrotask after render: it throws
 * every time with the per-test install and never with this one.
 *
 * A spec that wants to ASSERT on the scroll should spy on the prototype with
 * `vi.spyOn(Element.prototype, 'scrollIntoView')` and restore the spy, which
 * puts this no-op back rather than leaving the property undefined. See
 * src/test/scrollIntoViewPolyfill.test.tsx for the regression guard.
 */
if (typeof Element !== 'undefined' && typeof Element.prototype.scrollIntoView !== 'function') {
  Object.defineProperty(Element.prototype, 'scrollIntoView', {
    configurable: true,
    writable: true,
    value: function scrollIntoView(): void {
      /* jsdom has no layout, so there is nothing to scroll. */
    },
  });
}

client.setConfig({
  baseUrl: 'http://localhost',
});

/**
 * jsdom inherits Node's real `fetch`, so an un-stubbed request in a test does
 * not fail — it leaves the machine, and the suite's result becomes a property of
 * whatever the developer happens to be running. `ProviderCatalog.test.tsx` was
 * reaching a live `ollama serve` on 127.0.0.1:11434 and taking a different path
 * through `OllamaInlineCard` than CI takes.
 *
 * Installed LAST, after `client.setConfig`, because the generated client
 * resolves `globalThis.fetch` per call rather than capturing it at import time —
 * so order does not matter for correctness, but reading it here next to the base
 * URL it neutralises does. src/test/networkGuard.ts holds the reasoning and the
 * measured census of specs that already reach out.
 */
installOfflineFetch();
