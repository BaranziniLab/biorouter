import { useEffect, useState, type RefObject } from 'react';

/** False while the panel has no size: its chat is behind another one. */
export function useOnScreen(ref: RefObject<HTMLElement | null>): boolean {
  const [onScreen, setOnScreen] = useState(true);
  useEffect(() => {
    const element = ref.current;
    if (!element || typeof ResizeObserver === 'undefined') return;
    const resizes = new ResizeObserver(() =>
      setOnScreen(element.clientWidth > 0 || element.clientHeight > 0)
    );
    resizes.observe(element);
    return () => resizes.disconnect();
  }, [ref]);
  return onScreen;
}
