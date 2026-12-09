import type { CodingAgentStatusResponse } from './codingAgentStatus';

/**
 * The last coding-agent status this renderer probed, shared by every surface, and when
 * the probe behind it started.
 *
 * State only, with no runtime imports, so `test/setup.ts` can forget it between tests
 * without loading the status module a test may replace with a mock. The rules for
 * reading and refilling it live in `codingAgentControls.tsx`.
 */
export interface SharedCodingAgentStatus {
  status: Promise<CodingAgentStatusResponse>;
  /** When the probe behind `status` started (`Date.now()`). */
  startedAt: number;
  /** Whether `status` has resolved. */
  answered: boolean;
}

let shared: SharedCodingAgentStatus | null = null;

export function sharedCodingAgentStatus(): SharedCodingAgentStatus | null {
  return shared;
}

export function shareCodingAgentStatus(next: SharedCodingAgentStatus | null): void {
  shared = next;
}

/** Test-only: forget the shared status. */
export function resetSharedCodingAgentStatusForTests(): void {
  shared = null;
}
