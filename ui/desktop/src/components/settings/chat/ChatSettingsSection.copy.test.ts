import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { chatSectionsCopy } from './copy';

describe('Capabilities settings copy', () => {
  /**
   * The capability switches are defaults for NEW chats, and a person must not read them as
   * changing the chat they have open. The sentence moved from a paragraph under the header into
   * the header's InfoTip (spec §3.13); its two load-bearing clauses did not change.
   */
  it('states that capability switches are defaults for new chats', () => {
    expect(chatSectionsCopy.capabilitiesHelp).toContain('new chats start with');
    expect(chatSectionsCopy.capabilitiesHelp).toContain('Existing chats keep their current');
  });

  it('is the help the Capabilities section actually renders', () => {
    const source = readFileSync(join(__dirname, 'ChatSettingsSection.tsx'), 'utf8');
    expect(source).toContain('help={chatSectionsCopy.capabilitiesHelp}');
  });
});

describe('Contexts settings copy', () => {
  /**
   * The owner's rule of 2026-11-27, answer Q1: the curator line appears once per shelf, never on
   * each row. Contexts is the shelf of Biorouter's built-in skills, each of whose rows already
   * holds its own credit line as its InfoTip's second sentence, so the curator is the section
   * header's, in the words the BAAM page publishes (`credits.json`'s `curated_by`).
   */
  it("names the curator once, in the section header's InfoTip, in the published words", () => {
    const published = JSON.parse(
      readFileSync(join(__dirname, '../../baam/credits.fallback.json'), 'utf8')
    ) as { curated_by: string };
    expect(chatSectionsCopy.contextsHelp.endsWith(` ${published.curated_by}`)).toBe(true);
    const source = readFileSync(join(__dirname, 'ChatSettingsSection.tsx'), 'utf8');
    expect(source).toContain('help={chatSectionsCopy.contextsHelp}');
  });

  it('keeps the help to two sentences and says office instructions load only when needed', () => {
    const sentences = chatSectionsCopy.contextsHelp.match(/[^.]+\./g) ?? [];
    expect(sentences).toHaveLength(2);
    expect(chatSectionsCopy.contextsHelp).toContain('only for the tasks that need them');
  });
});
