import {
  codingAgentAccountStatus,
  codingAgentAccounts,
  codingAgentsStatus,
  deleteProviderProfile,
  signOutProviderAccount,
} from '../../api';
import { userActionHeaders } from '../../utils/userAction';

/**
 * `GET /coding_agents/status` — is each vendor CLI installed, and is the user
 * signed in on a *subscription*?
 *
 * ## Why this module exists at all
 *
 * It wraps the generated `codingAgentsStatus` rather than calling it at each use
 * site, so the two provider-keyed maps below sit next to the shape they describe.
 *
 * The local wire types mirror the generated `AgentAvailability` / `AuthState` /
 * `CodingAgentKind` and exist only so the card can switch exhaustively on the
 * five-arm auth union: the generator flattens a serde-tagged enum into a single
 * object type with every field optional, which type-checks but lets a missed arm
 * pass silently. If a future generator version emits a discriminated union, delete
 * these and import the generated ones.
 *
 * It is deliberately NOT a raw `fetch`: the generated client already carries the
 * ephemeral `baseUrl` and the per-launch `X-Secret-Key` that `renderer.tsx` set on
 * it. A hand-rolled fetch would have to re-derive both, which is a second source
 * of truth for the daemon's address.
 */

/** serde snake_case of the `CodingAgentKind` enum. */
export type CodingAgentKind = 'claude_code' | 'codex';

/**
 * `AuthState`, internally tagged on `state`.
 *
 * `signed_in_with_api_key` is **not** an error: the CLI works, it just bills per
 * token. Rendering it as a failure is the specific mistake the variant exists to
 * prevent — see `unavailable_error` in
 * `crates/biorouter/src/providers/coding_agent/mod.rs`.
 */
export type CodingAgentAuth =
  | { state: 'not_installed' }
  | { state: 'signed_out' }
  | { state: 'signed_in_subscription'; plan?: string | null; account?: string | null }
  | { state: 'signed_in_with_api_key' }
  | { state: 'indeterminate'; detail: string };

/** One CLI's full situation. camelCase on the wire. */
export interface CodingAgentAvailability {
  kind: CodingAgentKind;
  /** `"claude_code"` | `"codex"` — the `BIOROUTER_PROVIDER` value. */
  providerId: string;
  /** `"Claude Code"` | `"Codex"`. Never rendered from a literal here. */
  displayName: string;
  /** Absolute path of the resolved binary, or null when nothing was found. */
  path?: string | null;
  /** Raw first line of `--version`. */
  version?: string | null;
  auth: CodingAgentAuth;
  /** The command to run when `auth` says the user must act. */
  loginCommand: string;
  /** The command that installs the CLI. Shown, never executed — see the card. */
  installHint: string;
}

export interface CodingAgentStatusResponse {
  agents: CodingAgentAvailability[];
}

/**
 * Probe both CLIs.
 *
 * ⚠ A call can **spawn the vendor CLIs** (`--version` plus a credential probe),
 * which is why the card fetches on mount and on an explicit user action only, and
 * never polls. The daemon answers a plain read from a probe of the last few
 * seconds when it has one; `refresh` asks both CLIs now, and is for a person's
 * explicit check (Check again, I've signed in, the check after setup or an
 * update), never for a read on mount.
 */
export async function fetchCodingAgentStatus(
  options: { refresh?: boolean } = {}
): Promise<CodingAgentStatusResponse> {
  // The signed-in address is whole only for the person's own page: the request carries the
  // user-action proof, and without it the daemon answers with a short hint (`a…@example.com`).
  const { data } = await codingAgentsStatus({
    ...(options.refresh ? { query: { refresh: true } } : {}),
    headers: await userActionHeaders(),
    throwOnError: true,
  });
  return data as CodingAgentStatusResponse;
}

/**
 * The provider config key each agent declares — one required key, with a default,
 * which is the only thing making a keyless provider report as configured.
 *
 * ⚠ Both halves are load-bearing. `check_provider_configured` treats a provider as
 * unconfigured until the key is **actually saved**, default or no default, so the
 * ready path must write it (the `LLAMACPP_PORT` move in
 * `LlamaServerInlineCard.tsx`). And the value written is the bare command name,
 * not the absolute `path` the probe resolved: `resolve_binary` honours this key and
 * then does its own augmented PATH search, so the bare name keeps working after an
 * nvm/volta/asdf switch moves the binary, where a pinned absolute path would break
 * silently. A user whose CLI lives somewhere unusual overrides the key in Settings.
 */
export const AGENT_COMMAND_CONFIG: Record<CodingAgentKind, { key: string; value: string }> = {
  claude_code: { key: 'CLAUDE_CODE_COMMAND', value: 'claude' },
  codex: { key: 'CODEX_COMMAND', value: 'codex' },
};

/**
 * The fixed order these agents are offered in, wherever they are listed —
 * the provider catalog's "AI agents" section, and the onboarding card.
 *
 * ⚠ **The one definition of the SET as well as the order.** The provider ids are
 * the kinds (`CodingAgentAvailability.providerId` is `"claude_code"` |
 * `"codex"`, the `BIOROUTER_PROVIDER` value), so `providerOrdering.ts` imports
 * this rather than keeping a second list — a catalog that recognised these names
 * itself is how a third coding agent gets a status pill and no section, or a
 * section and no pill. `codingAgentStatus.test.ts` asserts it stays in step with
 * {@link AGENT_COMMAND_CONFIG}'s keys, which is what makes "one definition"
 * enforced rather than hoped for.
 *
 * The order itself is a habit rule, not a taxonomy one: both are Public, both
 * carry the same disclosure.
 */
export const CODING_AGENT_ORDER: readonly CodingAgentKind[] = ['claude_code', 'codex'];

/**
 * The metered, per-token provider for the same vendor — the alternative offered to
 * a user who is signed in with an API key.
 *
 * Copy only, and a deliberate exception to "never name a provider in the renderer":
 * the daemon does not serve this pairing, and the sentence is useless without it
 * ("use the metered provider instead" — which one?). It names providers that are
 * registered built-ins, so it cannot dangle.
 */
export const METERED_SIBLING: Record<CodingAgentKind, string> = {
  claude_code: 'Anthropic',
  codex: 'OpenAI',
};

/**
 * The plan each agent runs on, for the row's short line ("Your Claude subscription · no API key").
 *
 * Copy only, and the same deliberate exception as {@link METERED_SIBLING}: the daemon serves a
 * long description that names the plan inside a sentence ("Uses the Claude subscription you are
 * already signed in to, through your own installed `claude` command. No API key. Requires …"),
 * which a row truncated mid-word (vision FR-R1-8). The row shows this; the daemon's sentence stays
 * the row's tooltip and its accessible description.
 */
export const AGENT_SUBSCRIPTION: Record<CodingAgentKind, string> = {
  claude_code: 'Claude',
  codex: 'ChatGPT',
};

/** What one Claude Code or Codex account's folder holds. snake_case on the wire. */
export type CodingAgentAccountState =
  | 'not_checked'
  | 'not_installed'
  | 'not_signed_in'
  | 'signed_in'
  | 'signed_in_api_key'
  | 'unknown';

/** One account's row (`CodingAgentAccount`). camelCase on the wire. */
export interface CodingAgentAccount {
  /** `claude_code@lab`, or the bare provider id for the main account. */
  account: string;
  provider: string;
  /** "Claude Code (Lab)". */
  displayName: string;
  name?: string | null;
  main: boolean;
  state: CodingAgentAccountState;
  plan?: string | null;
  /** The whole address: only in an answer to the person's own page. */
  address?: string | null;
  /** `a…@example.com`, for everyone else. */
  hint?: string | null;
  /** Another account signed in to the same vendor account. */
  sameAccountAs?: string | null;
  checkedAt?: string | null;
  folder?: string | null;
  detail?: string | null;
  loginCommand: string;
}

/**
 * Read one account now (`GET /coding_agents/accounts/{account}/status`). It spawns that account's
 * CLI once, so it is called on a person's click and in a sign-in wait, never on a timer elsewhere.
 */
export async function fetchAccountStatus(account: string): Promise<CodingAgentAccount> {
  const { data } = await codingAgentAccountStatus({
    path: { account },
    headers: await userActionHeaders(),
    throwOnError: true,
  });
  return data as CodingAgentAccount;
}

/** Every stored account with its last known state (`GET /coding_agents/accounts`). */
export async function fetchCodingAgentAccounts(): Promise<CodingAgentAccount[]> {
  const { data } = await codingAgentAccounts({
    headers: await userActionHeaders(),
    throwOnError: true,
  });
  return ((data as { accounts?: CodingAgentAccount[] } | undefined)?.accounts ?? []).slice();
}

/** Sign a stored account out on this computer, under its own folder. Never a main account. */
export async function signOutAccount(account: string): Promise<CodingAgentAccount> {
  const [provider, alias] = account.split('@');
  const { data } = await signOutProviderAccount({
    path: { provider, alias },
    headers: await userActionHeaders(),
    throwOnError: true,
  });
  return data as CodingAgentAccount;
}

/** How a removal went: done, or refused with the daemon's sentence. */
export type RemoveAccountResult =
  | { removed: true }
  | {
      removed: false;
      message: string;
      /** The sign-out could not finish (the daemon's 424): "Remove anyway" may follow. */
      mayRemoveAnyway: boolean;
    };

/**
 * Remove a stored account: a Claude Code or Codex account is signed out first. `anyway` removes it
 * without the sign-out, after one that could not finish.
 */
export async function removeAccount(account: string, anyway = false): Promise<RemoveAccountResult> {
  const [provider, alias] = account.split('@');
  const { error, response } = (await deleteProviderProfile({
    path: { provider, alias },
    query: anyway ? { anyway: true } : undefined,
    headers: await userActionHeaders(),
  })) as { error?: unknown; response?: Response };
  if (error === undefined) return { removed: true };
  return {
    removed: false,
    message: typeof error === 'string' ? error : '',
    mayRemoveAnyway: response?.status === 424,
  };
}
