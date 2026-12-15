/**
 * Put focus on a part of the page that is not a control: its main content, a transcript. The next
 * Tab then walks into that part, and the arrow keys scroll it.
 *
 * Such a part is not focusable by itself, so it gets `tabindex="-1"` for exactly as long as it
 * holds this focus, and loses it when focus moves on: a lasting `tabindex` would make every click
 * on its blank space focus the whole region. Its outline is held back meanwhile. Like a tab panel
 * (D-15 in `main.css`), a region the next Tab leaves for a control inside gets no ring of its own,
 * and the UA's `outline: auto` would draw one around all of it. The `prefers-contrast` and
 * `forced-colors` ring is `!important` and still draws, as it does on every `[tabindex]`.
 *
 * Returns false when there is no region, or it would not take focus.
 */
export function focusRegion(region: HTMLElement | null | undefined): boolean {
  if (!region || region.closest('[inert]')) return false;

  const lent = !region.hasAttribute('tabindex');
  const outlineBefore = region.style.getPropertyValue('outline');
  const release = () => {
    // The window losing focus blurs the region too, but focus comes back to it.
    if (document.activeElement === region) return;
    region.removeEventListener('blur', release);
    region.removeAttribute('tabindex');
    if (outlineBefore) region.style.setProperty('outline', outlineBefore);
    else region.style.removeProperty('outline');
  };
  if (lent) {
    region.setAttribute('tabindex', '-1');
    region.style.setProperty('outline', 'none');
  }
  region.focus({ preventScroll: true });
  if (document.activeElement === region) {
    if (lent) region.addEventListener('blur', release);
    return true;
  }
  if (lent) release();
  return false;
}
