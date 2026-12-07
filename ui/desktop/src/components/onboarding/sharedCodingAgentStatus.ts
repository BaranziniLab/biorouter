import type { CodingAgentStatusResponse } from './codingAgentStatus';

/**
 * The last coding-agent status this renderer probed, shared by every surface, and when
 * the probe behind it started.
 *
 * State only, with no runtime imports, so `test/setup.ts` can forget it between tests
 * without loading the status module a test may replace with a mock. The rules for
 * reading and refilling it live in `codingAgentControls.tsx`.
 */
let shared: { status: Promise<CodingAgentStatusResponse>; startedAt: number } | null = null;

export function sharedCodingAgentStatus(): {
  status: Promise<CodingAgentStatusResponse>;
  startedAt: number;
} | null {
  return shared;
}

export function shareCodingAgentStatus(
  next: { status: Promise<CodingAgentStatusResponse>; startedAt: number } | null
): void {
  shared = next;
}

/** Test-only: forget the shared status. */
export function resetSharedCodingAgentStatusForTests(): void {
  shared = null;
}
