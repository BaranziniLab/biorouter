import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import CapabilityPageLinks from './CapabilityPageLinks';

describe('Capability pages', () => {
  it('offers all seven destinations from Advanced without a Models landing tab', () => {
    render(<CapabilityPageLinks />);
    const links = screen.getAllByRole('link');
    expect(links.map((link) => [link.textContent, link.getAttribute('href')])).toEqual([
      ['Skills', '#/skills?section=skillsCapability'],
      ['Knowledge', '#/knowledge?section=knowledgeCapability'],
      ['Dictionary', '#/dictionary'],
      ['Applications', '#/applications?section=applicationDrafterCapability'],
      ['Extensions', '#/extensions?section=extensionManagerCapability'],
      ['Crew', '#/crew?section=crewCapability'],
      ['Models', '#/models?section=defaultModel'],
    ]);
    expect(screen.queryByRole('tab')).toBeNull();
  });
});
