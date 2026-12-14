import { fireEvent, screen, waitFor } from '@testing-library/react';

export async function showLocal(builtin = false) {
  for (const key of builtin ? ['installed', 'builtin'] : ['installed']) {
    const toggle = await waitFor(() => {
      const button = document.querySelector<HTMLElement>('[data-library-fold="' + key + '"]');
      if (!button) throw new Error('Missing ' + key + ' disclosure');
      return button;
    });
    if (toggle.getAttribute('aria-expanded') !== 'true') fireEvent.click(toggle);
  }
}

export async function openCard(name: string) {
  const row = await rowOf(name);
  fireEvent.click(row.querySelector('[data-library-open]')!);
  return screen.findByRole('dialog');
}

export async function rowOf(name: string): Promise<HTMLElement> {
  return waitFor(() => {
    const row = Array.from(document.querySelectorAll<HTMLElement>('[data-skill-row]')).find(
      (candidate) =>
        candidate.querySelector('[data-library-open]')?.getAttribute('aria-label') === name
    );
    if (!row) throw new Error('Missing row ' + name);
    return row;
  });
}
