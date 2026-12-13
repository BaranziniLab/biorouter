import { expect, type Page } from '@playwright/test';

export const COMPONENT_LABELS = [
  'Workflows',
  'Scheduler',
  'Extensions',
  'Skills',
  'Knowledge',
  'Dictionary',
  'Applications',
  'Models',
] as const;

export type SidebarLabel =
  | (typeof COMPONENT_LABELS)[number]
  | 'Home'
  | 'New chat'
  | 'Crew'
  | 'History'
  | 'Settings';

export function sidebarTestId(label: string): string {
  return `sidebar-${label.toLowerCase().replace(/\s+/g, '-')}-button`;
}

async function revealNavigation(page: Page) {
  if (await page.locator('#conversations-column[data-mobile]').isVisible()) return;
  const toggle = page.getByTestId('titlebar-sidebar-toggle');
  await expect(toggle).toBeVisible();
  if (await page.locator('.shell-rail').isVisible()) return;
  if ((await toggle.getAttribute('aria-pressed')) === 'false') await toggle.click();
  await expect(page.getByTestId('sidebar-home-button')).toBeVisible();
}

export async function expandSidebarComponents(page: Page): Promise<void> {
  await revealNavigation(page);
  const disclosure = page.locator(
    '.shell-rail [data-label="Components"], [data-testid="sidebar-components-disclosure"]'
  );
  if (!(await disclosure.count())) return;
  if ((await disclosure.getAttribute('aria-expanded')) === 'true') return;
  await disclosure.click();
  await expect(disclosure).toHaveAttribute('aria-expanded', 'true');
}

export async function openSidebarEntry(page: Page, label: SidebarLabel): Promise<void> {
  if ((COMPONENT_LABELS as readonly string[]).includes(label)) {
    await expandSidebarComponents(page);
  } else {
    await revealNavigation(page);
  }
  const button = page.getByTestId(sidebarTestId(label));
  await expect(button).toBeVisible();
  await button.click();
}
