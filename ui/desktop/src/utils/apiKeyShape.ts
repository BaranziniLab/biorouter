/**
 * Whether a message the person is about to send holds something shaped like a provider key
 * (Models PR 4, decision 8). A key typed into a chat is an ordinary message: it is stored in the
 * session, in transcripts, exports and shares, and the chat's model reads it. The composer and
 * the message editor ask this before sending and warn, offering **Send anyway**, because the
 * person decides. A provider's key belongs in Model setup's card, whose password box writes it
 * straight to storage.
 *
 * The shapes are the distinctive prefixes Biorouter's provider auto-detection reads
 * (`candidates_for_key` in `crates/biorouter/src/providers/auto_detect.rs`) plus OpenAI's
 * `sk-`, AWS's access key ids, and Hugging Face and GitHub tokens. Those last two are the shapes
 * a question's answer is refused for too (`neverAsked.keys` in
 * `crates/biorouter-mcp/src/a2ui/catalog.json`), with the same lengths, so a typed message and
 * a typed answer warn about the same keys. A shape needs enough characters after its prefix to
 * be a key rather than a word that starts the same way.
 */
const KEY_SHAPES: ReadonlyArray<{ name: string; pattern: RegExp }> = [
  { name: 'Anthropic', pattern: /\bsk-ant-[A-Za-z0-9_-]{20,}/ },
  { name: 'OpenAI', pattern: /\bsk-(?:proj-|svcacct-)?[A-Za-z0-9_-]{20,}/ },
  { name: 'Google', pattern: /\bAIza[A-Za-z0-9_-]{30,}/ },
  { name: 'Groq', pattern: /\bgsk_[A-Za-z0-9]{20,}/ },
  { name: 'xAI', pattern: /\bxai-[A-Za-z0-9]{20,}/ },
  { name: 'AWS', pattern: /\b(?:AKIA|ASIA)[A-Z0-9]{16}\b/ },
  { name: 'Hugging Face', pattern: /\bhf_[A-Za-z0-9]{30,}/ },
  { name: 'GitHub', pattern: /\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{22,})/ },
];

/** The provider whose key shape `text` contains, or `null`. Anthropic's shape is read first. */
export function apiKeyShapeIn(text: string): string | null {
  for (const shape of KEY_SHAPES) {
    if (shape.pattern.test(text)) return shape.name;
  }
  return null;
}

/** What the composer and the message editor say about a message that holds a key shape. */
export const KEY_PASTE_COPY = {
  warning: (provider: string) =>
    `This looks like a key for ${provider}. Sent here, the model reads it.`,
  helpName: 'Keys in messages',
  help:
    'A message is saved in the chat and its exports, and the model reads it. Ask the chat to ' +
    'set up the provider and type the key into its card instead.',
  sendAnyway: 'Send anyway',
  saveAnyway: 'Save anyway',
} as const;
