import { describe, expect, it } from 'vitest';
import { formatExtensionName } from './ExtensionList';

describe('formatExtensionName', () => {
  it('formats ordinary extension identifiers', () => {
    expect(formatExtensionName('code_execution')).toBe('Code Execution');
    // An unknown key is read as words, with the letters it was written with.
    expect(formatExtensionName('auto-visualiser')).toBe('auto visualiser');
  });

  it('uses the proper display name for Chat Recall', () => {
    expect(formatExtensionName('chatrecall')).toBe('Chat Recall');
    expect(formatExtensionName('Chat Recall')).toBe('Chat Recall');
  });
});
