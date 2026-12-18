import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { load } from 'js-yaml';
import { describe, expect, it } from 'vitest';
import type { Workflow } from '../../api';
import { matchesWorkflowListing, workflowListing, workflowYaml } from './workflowListing';

describe('the bundled workflow listing', () => {
  it('matches the published BAAM card and the exact repository download', () => {
    const landing = resolve(__dirname, '../../../../../landing');
    const page = new DOMParser().parseFromString(
      readFileSync(resolve(landing, 'baam.html'), 'utf8'),
      'text/html'
    );
    const card = page.querySelector('.wf-card')!;
    const download = card.querySelector('a[download]')!;
    const href = download.getAttribute('href')!;
    expect(workflowListing.download).toEqual({
      filename: download.getAttribute('download'),
      url: new URL(href, 'https://biorouter.ucsf.edu/baam.html').href,
    });
    expect(workflowListing.name).toBe(card.querySelector('h3')?.textContent);
    expect(workflowListing.description).toBe(card.querySelector('.wf-desc')?.textContent);
    expect(workflowListing.tags).toEqual(
      [...card.querySelectorAll('.tag')].map((t) => t.textContent)
    );
    expect(workflowYaml).toBe(readFileSync(resolve(landing, href), 'utf8'));
  });

  it('recognizes field reordering but never infers ownership from title or ignores an edit', () => {
    const workflow = load(workflowYaml) as Workflow;
    const reordered = Object.fromEntries(Object.entries(workflow).reverse()) as Workflow;
    expect(matchesWorkflowListing(reordered)).toBe(true);
    expect(matchesWorkflowListing({ ...workflow, instructions: 'Edited' })).toBe(false);
    expect(matchesWorkflowListing({ ...workflow, activities: [] })).toBe(false);
    expect(matchesWorkflowListing({ ...workflow, prompt: 'Edited' })).toBe(false);
    expect(matchesWorkflowListing({ ...workflow, title: 'Renamed' })).toBe(false);
  });

  it('ignores the icon, so a copy saved before or after the listing had one still matches', () => {
    const workflow = load(workflowYaml) as Workflow;
    const icon =
      '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#3a62a3">\n' +
      '  <path d="M3 2.5L10 2.5L13 5.5L13 13.5L3 13.5Z"/>\n</svg>\n';
    // Not literals, so the test compiles before the generated `Workflow` type has `icon`.
    const withIcon = { ...workflow, icon };
    const withNoIcon = { ...workflow, icon: null };
    expect(matchesWorkflowListing(withIcon)).toBe(true);
    expect(matchesWorkflowListing(withNoIcon)).toBe(true);
    const editedWithIcon = { ...workflow, icon, instructions: 'Edited' };
    expect(matchesWorkflowListing(editedWithIcon)).toBe(false);
  });
});
