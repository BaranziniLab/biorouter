import {
  createContext,
  useCallback,
  useContext,
  useLayoutEffect,
  useState,
  type ReactNode,
} from 'react';
import type { MenuAction } from '../../../shortcuts/menuKeys';

/**
 * CONTENT DECLARES, THE BAR DRAWS (panel.md 8.1). A viewer says what its bar
 * holds as DATA (a view switch, a Copy, the items of the `⋯` menu), never as
 * portalled JSX, because only data can fold into a menu when the bar is narrow.
 *
 * One `BarSpecScope` per panel holds the spec of the content being shown. Every
 * layer of the body is wrapped in a `BarSpecGate`: the current layer's gate is
 * open, an outgoing layer's (the tab fading out for 125ms after a switch) is
 * shut, so a fading tab never puts its Copy or its switch beside the incoming
 * tab's. A layer that turns from current to outgoing changes a context value and
 * nothing else, so its subtree is not remounted, and what it had published is
 * taken back in the same commit.
 */

export interface BarSpec {
  view?: {
    value: string;
    options: { value: string; label: string }[];
    onChange(value: string): void;
  };
  /** 'Copy text', 'Copy picture', 'Copy address'. True when it copied. */
  copy?: {
    label: string;
    /** `host` is the bar: where a refused clipboard write may copy through the document. */
    run(host?: HTMLElement | null): boolean | Promise<boolean>;
    /** Its letter while it is in the `⋯` menu; an address has its own. */
    action?: 'copy' | 'copy-link';
  };
  /** Always in `⋯`. */
  more?: BarAction[];
}

export interface BarAction {
  id: string;
  /** Names its letter in the menu (`shortcuts/menuKeys.ts`); null has none on purpose. */
  action: MenuAction | null;
  label: string;
  run(): void;
  /** The visible reason; the item stays and is disabled. */
  unavailable?: string;
  checked?: boolean;
  /** A separator between groups. */
  group?: number;
}

export interface BarNavigation {
  canGoBack: boolean;
  canGoForward: boolean;
  isLoading: boolean;
  back(): void;
  forward(): void;
  reload(): void;
  stop(): void;
}

type Publish = (owner: symbol, spec: BarSpec | null) => void;

const PublishContext = createContext<Publish | null>(null);
const ShownSpecContext = createContext<BarSpec | null>(null);

/**
 * Owns the bar's spec for one panel. Wrap the bar AND the body in it. Two
 * contexts, so a publish re-renders the bar and never the viewer that published.
 */
export function BarSpecScope({ children }: { children: ReactNode }) {
  const [shown, setShown] = useState<{ owner: symbol; spec: BarSpec } | null>(null);
  const publish = useCallback<Publish>((owner, spec) => {
    setShown((current) => {
      if (spec)
        return current?.owner === owner && current.spec === spec ? current : { owner, spec };
      // Only the owner takes its spec back: an outgoing layer's cleanup never
      // clears what the incoming layer has already published.
      return current?.owner === owner ? null : current;
    });
  }, []);
  return (
    <PublishContext.Provider value={publish}>
      <ShownSpecContext.Provider value={shown?.spec ?? null}>{children}</ShownSpecContext.Provider>
    </PublishContext.Provider>
  );
}

/** Wraps every layer of the body. A `detached` (outgoing) layer publishes nothing. */
export function BarSpecGate({ detached, children }: { detached: boolean; children: ReactNode }) {
  const publish = useContext(PublishContext);
  return (
    <PublishContext.Provider value={detached ? null : publish}>{children}</PublishContext.Provider>
  );
}

/**
 * The viewer's declaration. Pass `null` for a bar with nothing of the content's
 * own. Published before paint, and taken back when the viewer unmounts or its
 * layer starts to leave. Memoize the spec: a new object re-renders the bar.
 */
export function useBarSpec(spec: BarSpec | null): void {
  const publish = useContext(PublishContext);
  const [owner] = useState(() => Symbol('bar-spec'));
  useLayoutEffect(() => {
    if (!publish) return;
    publish(owner, spec);
    return () => publish(owner, null);
  }, [publish, owner, spec]);
}

/** What the bar draws: the current layer's spec, or null. */
export function useShownBarSpec(): BarSpec | null {
  return useContext(ShownSpecContext);
}
