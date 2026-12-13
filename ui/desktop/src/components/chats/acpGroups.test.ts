import { describe, expect, it } from 'vitest';
import { acpGroupLabel, groupAcpChats } from './acpGroups';

describe('ACP chat groups', () => {
  it('uses client and stable project identity before folder, preserving activity order', () => {
    const chat = (project_id: string, project_name: string, working_dir = '/shared') => ({
      acp: { client: 'Explorer', project_id, project_name },
      working_dir,
    });
    const first = chat('one', 'Test');
    const second = chat('two', 'Dev');
    const older = chat('one', 'Old name', '/elsewhere');
    const other = { acp: { ...first.acp, client: 'Editor' }, working_dir: '/shared' };
    const legacy = { name: 'ACP Session', working_dir: '/shared' };
    const groups = groupAcpChats([first, second, older, other, legacy]);
    expect(groups.map((group) => [group.label, group.sessions])).toEqual([
      ['Explorer · Test', [first, older]],
      ['Explorer · Dev', [second]],
      ['Editor · Test', [other]],
    ]);
  });

  it('keeps distinct project names and paths separate without exposing full paths', () => {
    const chat = (working_dir: string, project_name?: string) => ({
      acp: { client: 'Editor', project_name },
      working_dir,
    });
    const groups = groupAcpChats([
      chat('/shared', 'Test'),
      chat('/shared', 'Dev'),
      chat('/a/notes/'),
      chat('/a/notes'),
      chat('/b/notes'),
    ]);
    expect(groups.map((group) => group.sessions.length)).toEqual([1, 1, 2, 1]);
    expect(acpGroupLabel(chat('C:\\workspace\\review'))).toBe('Editor · review');
    expect(acpGroupLabel(chat(''))).toBe('Editor');
  });
});
