/**
 * Where Biorouter really auto-compacts a chat, read the way the daemon reads it
 * (`auto_compact_trigger_tokens` in crates/biorouter/src/context_mgmt/mod.rs): at
 * the LOWER of the threshold share of the window (`BIOROUTER_AUTO_COMPACT_THRESHOLD`)
 * and an explicitly configured absolute token ceiling. An absent ceiling or
 * zero leaves the threshold share in charge.
 */
export const AUTO_COMPACT_THRESHOLD_KEY = 'BIOROUTER_AUTO_COMPACT_THRESHOLD';
export const AUTO_COMPACT_MAX_TOKENS_KEY = 'BIOROUTER_AUTO_COMPACT_MAX_TOKENS';
export const AUTO_COMPACT_DEFAULT_THRESHOLD = 0.8;

export function savedAutoCompactCeiling(v: unknown): number | null {
  let tokens: number | null = null;
  if (typeof v === 'number' && Number.isInteger(v) && v >= 0) {
    tokens = v;
  } else if (typeof v === 'string' && /^\d+$/.test(v.trim())) {
    tokens = Number(v.trim());
  }
  return tokens !== null && Number.isSafeInteger(tokens) && tokens > 0 ? tokens : null;
}

export interface AutoCompactTrigger {
  /** The share of the window, in percent (0 to 100, unrounded), where it fires. */
  pct: number;
  /** Tokens at which it fires. */
  tokens: number;
  /** The ceiling, not the share, is what fires first. */
  byCeiling: boolean;
}

/**
 * The effective trigger for a window of `windowTokens`, given the threshold as a
 * percent (`thresholdPct`, `null` when automatic compaction is off) and the
 * ceiling (`null` for none). `null` when nothing compacts or there is no window.
 */
export function effectiveAutoCompactTrigger(
  thresholdPct: number | null,
  windowTokens: number,
  ceiling: number | null
): AutoCompactTrigger | null {
  if (thresholdPct === null || !(windowTokens > 0)) return null;
  const fractionalTokens = windowTokens * (thresholdPct / 100);
  const byShare = Math.ceil(fractionalTokens - fractionalTokens * Number.EPSILON);
  if (ceiling !== null && ceiling < byShare) {
    return { pct: (ceiling / windowTokens) * 100, tokens: ceiling, byCeiling: true };
  }
  return { pct: thresholdPct, tokens: byShare, byCeiling: false };
}
