import { CARD_COPY } from './copy';

/** One fact on an open card as it reads, label and value: "Version 1.2.0". Null when absent. */
export function fact(card: HTMLElement, label: string): string | null {
  const term = [...card.querySelectorAll('dt')].find((node) => node.textContent === label);
  return term?.parentElement?.textContent ?? null;
}

/**
 * How the card must read a credit line: every word of it, "Made by" said once, and the value after
 * the label with a capital first letter and no full stop at its end.
 */
export function madeBy(line: string): string {
  const value = line.startsWith('Made by ') ? line.slice('Made by '.length) : line;
  return `${CARD_COPY.madeBy} ${value[0].toUpperCase()}${value.slice(1).replace(/\.$/, '')}`;
}

/** The curator BAAM names, as the card reads it. */
export const CURATOR = CARD_COPY.curatedBy + ' Wanjun Gu, Baranzini Lab, UCSF';
