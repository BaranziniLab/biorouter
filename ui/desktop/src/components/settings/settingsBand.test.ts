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
    const rules = css.replace(/\s+/g, ' ');
    for (const scope of ['@media (prefers-reduced-motion: reduce) {', '[data-reduce-motion]']) {
      const rule = rules.split(`${scope} .br-settings-page `)[1]?.split('}')[0];
      expect(rule, scope).toContain('.br-settings-collapse');
      expect(rule, scope).toContain('.br-theme-tile');
      expect(rule, scope).toContain('.br-settings-disclosure svg');
      expect(rule, scope).toContain('transition: none');
      expect(rule, scope).toContain('scale: none');
    }
  });
});
