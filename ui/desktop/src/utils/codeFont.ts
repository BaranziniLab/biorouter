let loading: Promise<boolean> | null = null;
let ready = false;

export function isCodeFontReady(): boolean {
  return ready;
}

/** A successful fallback match can still return an empty FontFace list. */
export function loadCodeFont(): Promise<boolean> {
  if (loading) return loading;
  loading = (async () => {
    try {
      const faces = await document.fonts?.load('12px "JetBrains Mono"', '0');
      ready = !!faces?.length;
      return ready;
    } catch {
      return false;
    }
  })();
  return loading;
}

export function resetCodeFontForTest(): void {
  loading = null;
  ready = false;
}
