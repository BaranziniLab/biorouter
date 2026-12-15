/**
 * The changes a person can pick under a figure: Larger text, Fewer labels and Other colors. In a
 * module of its own, because the composer reads the list and has no use for the fonts a figure's
 * document carries.
 */
export type QuickLook = 'larger' | 'fewer' | 'other';
export const QUICK_LOOKS: readonly QuickLook[] = ['larger', 'fewer', 'other'];
