import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it, vi } from 'vitest';

vi.mock('electron', () => ({
  app: { once: vi.fn(), on: vi.fn(), getPath: () => '/nonexistent' },
  BrowserWindow: class {},
  dialog: { showMessageBox: vi.fn() },
  shell: { openExternal: vi.fn() },
  session: { fromPartition: vi.fn() },
  WebContentsView: class {},
  ipcMain: { handle: vi.fn(), on: vi.fn() },
  Menu: class {},
  MenuItem: class {},
}));

import { decideAgentUse, siteOfUrl, SiteAnswerBook, type AgentUseFacts } from './embeddedBrowser';

/**
 * The one rule (context.md 4.1): whatever is open in a chat's panel is open to that chat's agent,
 * and with a public model a website needs the person's yes for its site in this chat.
 */

const page = (extra: Partial<AgentUseFacts> = {}): AgentUseFacts => ({
  chat: 'chat-a',
  panelTab: 'p-1',
  loaded: true,
  hidden: false,
  openedBy: 'person',
  local: false,
  app: false,
  appPrivateModel: null,
  ...extra,
});

describe('decideAgentUse', () => {
  it.each<[string, Partial<AgentUseFacts>, 'private' | 'public', 'yes' | 'no' | null, string]>([
    // gone comes first, whatever else holds
    ['another chat’s page', { chat: 'chat-b' }, 'private', 'yes', 'gone'],
    ['a page not bound to a tab', { panelTab: null }, 'private', null, 'gone'],
    ['a page with no document', { loaded: false }, 'private', null, 'gone'],
    ['a page with no chat yet', { chat: null }, 'private', null, 'gone'],
    ['a hidden page that is also gone', { hidden: true, loaded: false }, 'private', null, 'gone'],
    // hidden, for every model
    ['a hidden page, private model', { hidden: true }, 'private', null, 'hidden'],
    ['a hidden page, public model, answered yes', { hidden: true }, 'public', 'yes', 'hidden'],
    ['a hidden agent page', { hidden: true, openedBy: 'agent' }, 'private', null, 'hidden'],
    // a private model: every other page is open, no question
    ['the person’s page, private model', {}, 'private', null, 'yes'],
    ['a declined site, private model', {}, 'private', 'no', 'yes'],
    ['a local page, private model', { local: true }, 'private', null, 'yes'],
    ['an application, private model', { app: true }, 'private', null, 'yes'],
    // a public model
    ['a local page, public model', { local: true }, 'public', 'yes', 'local'],
    ['an application that did not say', { app: true }, 'public', 'yes', 'local'],
    [
      'an application on a private model',
      { app: true, appPrivateModel: true },
      'public',
      'yes',
      'local',
    ],
    [
      'an application on a public model',
      { app: true, appPrivateModel: false },
      'public',
      null,
      'ask',
    ],
    [
      'an answered application on a public model',
      { app: true, appPrivateModel: false },
      'public',
      'yes',
      'yes',
    ],
    ['a declined site', {}, 'public', 'no', 'declined'],
    ['a declined site the agent opened', { openedBy: 'agent' }, 'public', 'no', 'declined'],
    ['the person’s page, no answer', {}, 'public', null, 'ask'],
    ['the person’s page, answered yes', {}, 'public', 'yes', 'yes'],
    ['the agent’s own page, no answer', { openedBy: 'agent' }, 'public', null, 'yes'],
  ])('%s', (_name, facts, tier, answer, expected) => {
    expect(decideAgentUse(page(facts), 'chat-a', tier, answer)).toBe(expected);
  });
});

describe('siteOfUrl', () => {
  it.each([
    ['https://www.ucsf.edu/research', 'ucsf.edu'],
    ['https://pubmed.ncbi.nlm.nih.gov/?term=x', 'pubmed.ncbi.nlm.nih.gov'],
    ['http://EXAMPLE.test:8080/a', 'example.test'],
  ])('%s is the site %s', (url, site) => expect(siteOfUrl(url)).toBe(site));

  it.each(['about:blank', 'data:text/html,x', 'file:///etc/hosts', 'not a url', ''])(
    'gives no site for %s',
    (url) => expect(siteOfUrl(url)).toBeNull()
  );
});

describe('SiteAnswerBook', () => {
  it('keeps answers per chat, never across chats', () => {
    const book = new SiteAnswerBook();
    book.noteFrame('chat-a', 'public', 'claude_code');
    book.record('chat-a', 'ucsf.edu', 'yes', 'claude_code');
    expect(book.answer('chat-a', 'ucsf.edu')).toBe('yes');
    expect(book.answer('chat-b', 'ucsf.edu')).toBeNull();
    expect(book.answer('chat-a', null)).toBeNull();
  });

  it('empties a chat’s answers when its model becomes private', () => {
    const book = new SiteAnswerBook();
    book.noteFrame('chat-a', 'public', 'claude_code');
    book.record('chat-a', 'ucsf.edu', 'yes', 'claude_code');
    expect(book.noteFrame('chat-a', 'private', 'versa_azure')).toBe(true);
    expect(book.answer('chat-a', 'ucsf.edu')).toBeNull();
    // A second private frame changes nothing.
    expect(book.noteFrame('chat-a', 'private', 'versa_azure')).toBe(false);
  });

  it('empties them when another public provider speaks, and says so', () => {
    const book = new SiteAnswerBook();
    book.noteFrame('chat-a', 'public', 'claude_code');
    book.record('chat-a', 'ucsf.edu', 'no', 'claude_code');
    expect(book.noteFrame('chat-a', 'public', 'claude_code')).toBe(false);
    expect(book.answer('chat-a', 'ucsf.edu')).toBe('no');
    expect(book.noteFrame('chat-a', 'public', 'codex')).toBe(true);
    expect(book.answer('chat-a', 'ucsf.edu')).toBeNull();
  });

  it('keeps an answer taken before any frame for the provider it was given for', () => {
    const book = new SiteAnswerBook();
    book.record('chat-a', 'ucsf.edu', 'yes', 'codex');
    expect(book.noteFrame('chat-a', 'public', 'codex')).toBe(false);
    expect(book.answer('chat-a', 'ucsf.edu')).toBe('yes');
    book.record('chat-b', 'ucsf.edu', 'yes', 'codex');
    expect(book.noteFrame('chat-b', 'public', 'claude_code')).toBe(true);
    expect(book.answer('chat-b', 'ucsf.edu')).toBeNull();
  });

  it('forgets a deleted chat, and everything at quit', () => {
    const book = new SiteAnswerBook();
    book.record('chat-a', 'a.test', 'yes', 'codex');
    book.record('chat-b', 'b.test', 'yes', 'codex');
    book.forget('chat-a');
    expect(book.answer('chat-a', 'a.test')).toBeNull();
    expect(book.answer('chat-b', 'b.test')).toBe('yes');
    book.clear();
    expect(book.answer('chat-b', 'b.test')).toBeNull();
  });
});

describe('what the source keeps', () => {
  const source = readFileSync(join(__dirname, 'embeddedBrowser.ts'), 'utf8');

  it('writes no answer to disk', () => {
    const book = source.slice(
      source.indexOf('export class SiteAnswerBook'),
      source.indexOf('const siteAnswers = new SiteAnswerBook')
    );
    expect(book).not.toMatch(/writeFile|appendFile|localStorage|electron-store/);
  });

  it('clears every answer when the app quits', () => {
    expect(source).toMatch(/before-quit['"],\s*\(\)\s*=>\s*siteAnswers\.clear\(\)/);
  });

  it('labels no tab "Biorouter 1" any more', () => {
    expect(source).not.toContain('nextAgentLabel');
    expect(source).not.toContain('agentLabel');
  });
});
