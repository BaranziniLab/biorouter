import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

const css = readFileSync(join(__dirname, 'settings.css'), 'utf8');
const view = readFileSync(join(__dirname, 'SettingsView.tsx'), 'utf8');

describe('the single Settings page', () => {
  it('keeps the title in the shared page header above a single scroll area', () => {
    expect(view).toMatch(/<PageHeader title=\{settingsShellCopy.title\} \/>\s*<ScrollArea /);
    expect(view.match(/<ScrollArea /g)).toHaveLength(1);
    expect(view).not.toContain('TabsList');
  });

  it('applies the responsive layout to the reading column rather than the window', () => {
    expect(view).toMatch(/import\s+'\.\/settings\.css'/);
    expect(view).toMatch(/<ReadableContent[^>]+>\s*<div className="br-settings-page">/);
    expect(css).toMatch(/\.br-settings-page\s*\{\s*container:\s*settings \/ inline-size/);
    expect(css).toMatch(/@container settings \(width < 640px\)/);
  });

  it('honours the OS and application reduced motion preferences', () => {
    expect(css).toContain('@media (prefers-reduced-motion: reduce)');
    expect(css).toContain('[data-reduce-motion] .br-settings-page');
  });
});
