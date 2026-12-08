import { useFontSize } from '../hooks/useFontSize';
import { suspendTransitionsForThemeChange } from '../styles/motion';
import { THEME_FAMILY_IDS } from '../styles/themes.generated';
import { parseThemeAppearanceView } from '../utils/themeAppearance';
import React, { createContext, useContext, useEffect, useRef, useState, useCallback } from 'react';
import { registerGroupApplier } from '../settings/windowOwners';
import { noteWindowSettingChanged } from '../settings/windowSettingChanged';

type ThemePreference = 'light' | 'dark' | 'system';
type ResolvedTheme = 'light' | 'dark';
/**
 * Every theme family, in the order they appear in the Appearance settings.
 *
 * This is the single source of truth: `loadThemeFamily`, the cross-window IPC
 * convergence guard, and `ThemeFamilySelector` all derive from it, so adding a
 * family is one edit rather than three hardcoded string comparisons.
 *
 * `index.html`'s pre-hydration script cannot import TypeScript and duplicates
 * this list deliberately — keep the two in lockstep, exactly as
 * `loadThemePreference` already is.
 */
/**
 * Every theme family, derived from the generated theme data — the ONE list.
 * There used to be three hand-maintained copies of this (here, index.html's
 * pre-hydration script, and the picker), kept in step by a test rather than by
 * construction. Adding a family is now a single file in themes/.
 */
export const THEME_FAMILIES = THEME_FAMILY_IDS;

/**
 * The theme *family* — orthogonal to light/dark. `parchment` is the warm
 * default; `alma-mater` is the UCSF brand palette; `roche-limit` is the
 * JupyterLab-inspired white/grey/orange palette. Written to `data-theme` on
 * <html>; main.css re-colours the same semantic tokens per family.
 */
export type ThemeFamily = (typeof THEME_FAMILIES)[number];

function isThemeFamily(value: unknown): value is ThemeFamily {
  return THEME_FAMILIES.includes(value as ThemeFamily);
}

interface ThemeContextValue {
  userThemePreference: ThemePreference;
  setUserThemePreference: (pref: ThemePreference) => void;
  resolvedTheme: ResolvedTheme;
  themeFamily: ThemeFamily;
  setThemeFamily: (family: ThemeFamily) => void;
}

const ThemeContext = createContext<ThemeContextValue | null>(null);

function getSystemTheme(): ResolvedTheme {
  return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
}

function resolveTheme(preference: ThemePreference): ResolvedTheme {
  if (preference === 'system') {
    return getSystemTheme();
  }
  return preference;
}

/** Exported for tests only — the default-theme rules must stay pinned, and
 *  must stay in lockstep with index.html's pre-hydration script. */
export const loadThemePreferenceForTest = (): ThemePreference => loadThemePreference();

function loadThemePreference(): ThemePreference {
  const useSystemTheme = localStorage.getItem('use_system_theme');
  if (useSystemTheme === 'true') {
    return 'system';
  }
  // An explicit choice of light or dark. `saveThemePreference` writes both keys
  // together, and older builds wrote `theme` alone — so a stored `theme` means
  // the user picked one. Honour it; never drag someone back to auto on upgrade.
  const savedTheme = localStorage.getItem('theme');
  if (savedTheme === 'dark' || savedTheme === 'light') {
    return savedTheme;
  }

  // Nothing stored: a fresh install. Follow the OS, so the app opens dark at
  // night and light by day.
  //
  // This branch used to `return 'light'`, which ALSO made it a bug rather than
  // just a default: index.html's pre-hydration script already resolves an
  // unset preference to the system theme (`savedTheme ? … : systemPrefersDark`),
  // so on a dark-mode machine the window painted DARK and then React hydrated
  // and forced it LIGHT — a flash on every launch, because the two disagreed
  // about the same question. This keeps them in lockstep; change them together.
  return 'system';
}

function saveThemePreference(preference: ThemePreference): void {
  if (preference === 'system') {
    localStorage.setItem('use_system_theme', 'true');
  } else {
    localStorage.setItem('use_system_theme', 'false');
    localStorage.setItem('theme', preference);
  }
}

function applyThemeToDocument(theme: ResolvedTheme): void {
  const root = document.documentElement;
  // A theme change is a jump, not an element changing: still every transition for the frame it
  // lands in, or buttons and rows walk to the new colours over 95 to 125ms (vision V4-15). Only
  // when the mode really changes, so a mount and the effect that follows a click start none.
  //
  // "The mode" is whether the page is dark, which is the one class the stylesheet reads. Asking
  // whether `theme`'s own class is present instead made a light page with no `light` class (a
  // bare <html>, or one stamped by an older index.html) look like a change on every mount, and
  // the frame that stilled every transition included the boot splash's 260ms fade-out (vision
  // FR-R4-1). index.html now stamps `light` too; this does not depend on it.
  const isDarkNow = root.classList.contains('dark');
  if (isDarkNow !== (theme === 'dark')) suspendTransitionsForThemeChange(root);
  const toRemove = theme === 'dark' ? 'light' : 'dark';
  root.classList.add(theme);
  root.classList.remove(toRemove);
}

function loadThemeFamily(): ThemeFamily {
  const stored = localStorage.getItem('theme_family');
  return isThemeFamily(stored) ? stored : 'parchment';
}

function saveThemeFamily(family: ThemeFamily): void {
  localStorage.setItem('theme_family', family);
}

function applyFamilyToDocument(family: ThemeFamily): void {
  // `data-theme` sits alongside the `.dark`/`.light` class; main.css scopes the
  // Alma Mater token overrides to `[data-theme='alma-mater']`. Parchment has no
  // matching rules, so the bare `:root`/`.dark` defaults render.
  const root = document.documentElement;
  // Same as the mode: a palette change is a jump (vision V4-15), and only a real change counts.
  if (root.getAttribute('data-theme') !== family) suspendTransitionsForThemeChange(root);
  root.setAttribute('data-theme', family);
}

interface ThemeProviderProps {
  children: React.ReactNode;
}

export function ThemeProvider({ children }: ThemeProviderProps) {
  useFontSize();
  const [userThemePreference, setUserThemePreferenceState] =
    useState<ThemePreference>(loadThemePreference);
  const [resolvedTheme, setResolvedTheme] = useState<ResolvedTheme>(() =>
    resolveTheme(loadThemePreference())
  );
  const [themeFamily, setThemeFamilyState] = useState<ThemeFamily>(loadThemeFamily);

  // The other axis is read from refs, never from a render's closure: two quick clicks (mode, then
  // palette) must broadcast the pair the person chose, not the palette with the mode one render old.
  // The refs move with every write, so a window applier (agent-settings S4) reads back at once.
  const preferenceRef = useRef(userThemePreference);
  const familyRef = useRef(themeFamily);

  /** Hold, store and show one mode-and-palette pair. Broadcasts nothing. */
  const commitAppearance = useCallback((preference: ThemePreference, family: ThemeFamily) => {
    preferenceRef.current = preference;
    familyRef.current = family;
    setUserThemePreferenceState(preference);
    saveThemePreference(preference);
    const resolved = resolveTheme(preference);
    setResolvedTheme(resolved);
    setThemeFamilyState(family);
    saveThemeFamily(family);
    applyThemeToDocument(resolved);
    applyFamilyToDocument(family);
    return resolved;
  }, []);

  /** A person's choice in this window: commit it, then tell the other windows the whole pair. */
  const broadcastAppearance = useCallback(
    (preference: ThemePreference, family: ThemeFamily) => {
      const resolved = commitAppearance(preference, family);
      // Broadcast to other windows via Electron (carry the family so windows converge).
      // ⚠ Optional-called on the METHOD, not only the bridge: a `biorouter serve`
      // browser installs a bridge with no other windows and no such method, and a
      // throw here escaped every Mode and Palette click there (renderer.tsx).
      window.electron?.broadcastThemeChange?.({
        mode: resolved,
        useSystemTheme: preference === 'system',
        theme: resolved,
        themeFamily: family,
      });
    },
    [commitAppearance]
  );

  const setUserThemePreference = useCallback(
    (preference: ThemePreference) => broadcastAppearance(preference, familyRef.current),
    [broadcastAppearance]
  );

  const setThemeFamily = useCallback(
    (family: ThemeFamily) => broadcastAppearance(preferenceRef.current, family),
    [broadcastAppearance]
  );

  // A chat's change to the appearance (agent-settings S4): every window receives the delta and
  // applies it itself, so this lands one mode-and-palette pair here and broadcasts nothing.
  useEffect(
    () =>
      registerGroupApplier('appearance', {
        read: (id) => (id === 'appearance.theme' ? preferenceRef.current : familyRef.current),
        write: (values) => {
          const mode = values['appearance.theme'];
          const family = values['appearance.palette'];
          commitAppearance(
            mode === 'light' || mode === 'dark' || mode === 'system' ? mode : preferenceRef.current,
            isThemeFamily(family) ? family : familyRef.current
          );
        },
      }),
    [commitAppearance]
  );

  // This window's mode or palette moved (a click here, another window's broadcast, the app
  // menu, a chat's change): its settings report goes to the daemon now, not at the next heartbeat
  // (agent-settings S4). Not on the first render: the report at start covers it.
  const appearanceShown = useRef(false);
  useEffect(() => {
    if (!appearanceShown.current) {
      appearanceShown.current = true;
      return;
    }
    noteWindowSettingChanged();
  }, [userThemePreference, themeFamily]);

  // Listen for system theme changes when preference is 'system'
  useEffect(() => {
    if (userThemePreference !== 'system') return;

    const mediaQuery = window.matchMedia('(prefers-color-scheme: dark)');

    const handleChange = () => {
      setResolvedTheme(getSystemTheme());
    };

    mediaQuery.addEventListener('change', handleChange);
    return () => mediaQuery.removeEventListener('change', handleChange);
  }, [userThemePreference]);

  // Listen for theme changes from other windows (via Electron IPC)
  useEffect(() => {
    if (!window.electron) return;

    const handleThemeChanged = (_event: unknown, ...args: unknown[]) => {
      const themeData = args[0] as {
        useSystemTheme: boolean;
        theme: string;
        themeFamily?: string;
      };
      const newPreference: ThemePreference = themeData.useSystemTheme
        ? 'system'
        : themeData.theme === 'dark'
          ? 'dark'
          : 'light';

      preferenceRef.current = newPreference;
      setUserThemePreferenceState(newPreference);
      saveThemePreference(newPreference);
      setResolvedTheme(resolveTheme(newPreference));

      // The native app menu broadcasts without a family; only converge when present.
      if (isThemeFamily(themeData.themeFamily)) {
        familyRef.current = themeData.themeFamily;
        setThemeFamilyState(themeData.themeFamily);
        saveThemeFamily(themeData.themeFamily);
        applyFamilyToDocument(themeData.themeFamily);
      }
    };

    return window.electron.on?.('theme-changed', handleThemeChanged);
  }, []);

  // Apply theme to document whenever resolvedTheme changes — and to the native
  // window behind it. That background is what shows wherever a late frame does
  // not reach during a resize; left at Electron's default it was a white band
  // across a dark app (utils/windowCanvas.ts). On mount too, not only on a
  // change: the window was created with the theme the app last showed, which is
  // not this one when the OS flipped while the app was closed. Optional-called,
  // because a browser surface's bridge has no window to paint.
  useEffect(() => {
    applyThemeToDocument(resolvedTheme);
    window.electron?.setWindowCanvas?.(resolvedTheme);
  }, [resolvedTheme]);

  // Apply the theme family (data-theme) whenever it changes. The pre-hydration
  // script in index.html sets it first so there is no flash on load.
  useEffect(() => {
    applyFamilyToDocument(themeFamily);
  }, [themeFamily]);

  // Tell main the appearance as words (DD-99): on mount and on every change of mode, family or
  // preference, so the dictation indicator, which has no stylesheet of its own, wears this
  // family's accent in this mode, and keeps it while no chat window is open (main persists it).
  // A family id, a mode and a boolean, never a colour (utils/themeAppearance.ts). Optional-called
  // on the method, like `setWindowCanvas`: a `biorouter serve` browser's bridge has none.
  useEffect(() => {
    window.electron?.setThemeAppearance?.({
      family: themeFamily,
      mode: resolvedTheme,
      followsSystem: userThemePreference === 'system',
    });
  }, [resolvedTheme, themeFamily, userThemePreference]);

  const value: ThemeContextValue = {
    userThemePreference,
    setUserThemePreference,
    resolvedTheme,
    themeFamily,
    setThemeFamily,
  };

  return <ThemeContext.Provider value={value}>{children}</ThemeContext.Provider>;
}

/** What the document shows now: the class and `data-theme` index.html's script stamped. */
function documentAppearance(): { family: ThemeFamily; mode: ResolvedTheme } {
  const root = document.documentElement;
  const family = root.getAttribute('data-theme');
  return {
    family: isThemeFamily(family) ? family : 'parchment',
    mode: root.classList.contains('dark') ? 'dark' : 'light',
  };
}

const ignoreThemeChoice = () => undefined;

/**
 * A theme for a window that shows main's appearance rather than its own: the dictation review
 * card (DD-99). That window has no Appearance controls, and it may run in a session whose
 * `localStorage` holds no theme at all (main opens it on the default session when no chat window
 * exists), so the family and mode `index.html` stamped can be Parchment and the system mode
 * whatever the person chose.
 *
 * It starts from what the document shows, then asks main (`getThemeAppearance`) and follows every
 * change main announces (`onThemeAppearance`), applying each to the document as a chat window
 * would. Every answer is checked again here (a known family and a mode); anything else is ignored.
 * It never reports an appearance and never writes `localStorage`: the person's choice is made in a
 * chat window, so the setters do nothing. Without the bridge methods (a browser surface) it keeps
 * the document's theme.
 */
export function MainAppearanceThemeProvider({ children }: ThemeProviderProps) {
  const [appearance, setAppearance] = useState(documentAppearance);

  useEffect(() => {
    let live = true;
    const adopt = (raw: unknown) => {
      const next = parseThemeAppearanceView(raw);
      if (!live || !next || !isThemeFamily(next.family)) return;
      const family = next.family;
      setAppearance((current) =>
        current.family === family && current.mode === next.mode
          ? current
          : { family, mode: next.mode }
      );
    };
    const unsubscribe = window.electron?.onThemeAppearance?.(adopt);
    const pending = window.electron?.getThemeAppearance?.();
    void pending?.then(adopt, () => undefined);
    return () => {
      live = false;
      unsubscribe?.();
    };
  }, []);

  useEffect(() => {
    applyThemeToDocument(appearance.mode);
    applyFamilyToDocument(appearance.family);
  }, [appearance]);

  const value: ThemeContextValue = {
    userThemePreference: appearance.mode,
    setUserThemePreference: ignoreThemeChoice,
    resolvedTheme: appearance.mode,
    themeFamily: appearance.family,
    setThemeFamily: ignoreThemeChoice,
  };

  return <ThemeContext.Provider value={value}>{children}</ThemeContext.Provider>;
}

export function useTheme(): ThemeContextValue {
  const context = useContext(ThemeContext);
  if (!context) {
    throw new Error('useTheme must be used within a ThemeProvider');
  }
  return context;
}

/// The resolved theme, or `light` when rendered outside a `ThemeProvider`.
///
/// For leaf components (e.g. a syntax-highlighted code block) that want to match
/// the theme but must not force every caller — including tests and standalone
/// renders — to wrap themselves in a provider.
export function useResolvedTheme(): 'light' | 'dark' {
  return useContext(ThemeContext)?.resolvedTheme ?? 'light';
}

/// The active theme family, or `parchment` when rendered outside a `ThemeProvider`.
///
/// Non-throwing (like `useResolvedTheme`) so leaf components — the code block, the
/// artifact preview, and the standalone harness — can match the family without
/// forcing every caller into a provider.
export function useThemeFamily(): ThemeFamily {
  return useContext(ThemeContext)?.themeFamily ?? 'parchment';
}
