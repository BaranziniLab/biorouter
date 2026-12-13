/**
 * Class strings shared by the document tab strips (the chat strip and the
 * terminal dock), kept free of React so a Chromium test can paint exactly what
 * the strips render (`tabFill.browser.test.ts`).
 */

/**
 * A tab's close control: a 20px ghost, shown on hover or keyboard focus and never
 * resting on every tab (vision checklist 8). Its hover is the 5% ink overlay
 * rather than a fill token, because it sits on whatever the tab under it paints
 * (nothing, the hover overlay or the selected fill) and a fixed fill vanishes on
 * one of them: the old `--background-medium` equalled the selected fill in dark
 * (R-27). The preview panel's tabs draw the same control.
 */
export const TAB_CLOSE_CLASS =
  'br-tab__close text-text-muted hover:bg-overlay-hover hover:text-text-default';

/** New chat and New terminal use the same trailing slot. */
export const TAB_NEW_CLASS =
  'br-tab-new text-text-muted transition-colors hover:bg-overlay-hover hover:text-text-default';
