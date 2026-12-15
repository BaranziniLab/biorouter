import { CARD_COPY } from './copy';

/** One fact on an open card as it reads, label and value: "Version 1.2.0". Null when absent. */
export function fact(card: HTMLElement, label: string): string | null {
  const term = [...card.querySelectorAll('dt')].find((node) => node.textContent === label);
  return term?.parentElement?.textContent ?? null;
}

/** How the card must read a credit line: every word of it, and "Made by" said once. */
export function madeBy(line: string): string {
  return line.startsWith('Made by ') ? line : CARD_COPY.madeBy + ' ' + line;
}

/** The curator BAAM names, as the card reads it. */
export const CURATOR = CARD_COPY.curatedBy + ' Wanjun Gu, Baranzini Lab, UCSF.';
