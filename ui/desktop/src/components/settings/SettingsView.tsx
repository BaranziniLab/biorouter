import { useEffect, useRef, useState } from 'react';
import { ScrollArea } from '../ui/scroll-area';
import { View, ViewOptions } from '../../utils/navigationUtils';
import AppSettingsSection from './app/AppSettingsSection';
import { ExtensionConfig } from '../../api';
import { MainPanelLayout } from '../Layout/MainPanelLayout';
import { readDisclosureAcknowledgement } from '../privacy/disclosureCopy';
import { ReadableContent } from '../Layout/ReadableContent';
import { PageHeader } from '../Layout/PageHeader';
import { prefersReducedMotion } from '../../styles/motion';
import { settingsShellCopy } from './app/copy';
import { useWarmSettings } from './warmSettings';
import { resolveSettingsDeepLink } from './settingsSections';
import './settings.css';

export type SettingsViewOptions = {
  deepLinkConfig?: ExtensionConfig;
  showEnvVars?: boolean;
  section?: string;
};

/** How long a deep-linked section keeps its highlight (the `.br-highlight` wash's own length). */
const HIGHLIGHT_MS = 1600;
/** How long to wait for a deep-linked section that loads asynchronously before giving up. */
const FIND_SECTION_MS = 2000;
/**
 * How long a deep-linked section is kept in view after the scroll while the sections above it
 * finish loading (Privacy, Usage): each one that grows pushes the target down, and the reset
 * controls at the foot of the page used to land the person on Privacy instead (S5-6).
 */
const SETTLE_SECTION_MS = 1500;
/** What the person does that hands the scroll back to them. */
const TAKE_SCROLL_EVENTS = ['wheel', 'touchstart', 'pointerdown', 'keydown'] as const;

export default function SettingsView({
  onClose,
  viewOptions,
}: {
  onClose: () => void;
  setView: (view: View, viewOptions?: ViewOptions) => void;
  viewOptions: SettingsViewOptions;
}) {
  const target = resolveSettingsDeepLink(viewOptions.section);
  const [pendingSection, setPendingSection] = useState(target?.sectionId);
  useEffect(() => {
    setPendingSection(target?.sectionId);
  }, [target?.sectionId, viewOptions.section]);

  useEffect(() => {
    void readDisclosureAcknowledgement();
  }, []);
  useWarmSettings();

  // The highlighted row and what clears it. Held outside the scroll effect: that effect re-runs
  // (and cleans up) the moment it clears `pendingSection`, which must not cancel the highlight's
  // own end.
  const highlight = useRef<{ target: HTMLElement; end: () => void } | null>(null);
  // What stops keeping a deep-linked section in view; held outside the effect for the same reason.
  const settle = useRef<(() => void) | null>(null);
  useEffect(
    () => () => {
      highlight.current?.end();
      settle.current?.();
    },
    []
  );

  /** Keep `section` at the top while the page above it is still growing: whenever the scroller's
   *  height changes, scroll to it again, at once. The person's own wheel, touch, click or key
   *  ends it, and so does the time limit. */
  const keepInView = (section: HTMLElement) => {
    settle.current?.();
    const scroller = section.closest<HTMLElement>('[data-radix-scroll-area-viewport]');
    if (!scroller) return;
    let height = scroller.scrollHeight;
    let frame = 0;
    let stopped = false;
    const started = performance.now();
    const stop = () => {
      stopped = true;
      window.cancelAnimationFrame(frame);
      for (const type of TAKE_SCROLL_EVENTS) window.removeEventListener(type, stop, true);
      if (settle.current === stop) settle.current = null;
    };
    const check = () => {
      // A frame already queued when the person took the scroll does nothing.
      if (stopped) return;
      if (scroller.scrollHeight !== height) {
        height = scroller.scrollHeight;
        section.scrollIntoView({ behavior: 'auto', block: 'start' });
      }
      if (performance.now() - started < SETTLE_SECTION_MS) {
        frame = window.requestAnimationFrame(check);
      } else {
        stop();
      }
    };
    for (const type of TAKE_SCROLL_EVENTS) {
      window.addEventListener(type, stop, { capture: true, passive: true });
    }
    frame = window.requestAnimationFrame(check);
    settle.current = stop;
  };

  /** Wash `target` (`.br-highlight`) until its animation ends, with a timer for a renderer that
   *  never runs one (and for reduced motion's hold, which ends on its own schedule). */
  const highlightRow = (target: HTMLElement) => {
    highlight.current?.end();
    let timer = 0;
    const end = () => {
      window.clearTimeout(timer);
      target.removeEventListener('animationend', onAnimationEnd);
      target.classList.remove('br-highlight');
      if (highlight.current?.target === target) highlight.current = null;
    };
    // A child's animation bubbles here too, and must not end the wash early.
    const onAnimationEnd = (event: AnimationEvent) => {
      if (event.target === target) end();
    };
    target.classList.add('br-highlight');
    target.addEventListener('animationend', onAnimationEnd);
    timer = window.setTimeout(end, HIGHLIGHT_MS);
    highlight.current = { target, end };
  };

  // Scroll a deep-linked section into view and highlight its first row (the control the link
  // names: Approval mode, Open links in, Version), or the row a section names itself because
  // another stands above it (Privacy tiers). Sections such as Privacy
  // and Usage load asynchronously, so the element is looked for on each frame for a short while.
  // A section that holds no row (a card, a list of its own) is washed whole.
  useEffect(() => {
    if (!pendingSection) return;
    let frame = 0;
    const started = performance.now();
    const find = () => {
      const section = document.getElementById(pendingSection);
      if (section) {
        section.scrollIntoView({
          behavior: prefersReducedMotion() ? 'auto' : 'smooth',
          block: 'start',
        });
        const named = section.dataset.deepLinkRow;
        const row = named ? `[data-setting-id='${named}']` : '.biorouter-settings-row';
        highlightRow(section.querySelector<HTMLElement>(row) ?? section);
        keepInView(section);
        setPendingSection(undefined);
        return;
      }
      if (performance.now() - started < FIND_SECTION_MS) {
        frame = window.requestAnimationFrame(find);
      } else {
        setPendingSection(undefined);
      }
    };
    frame = window.requestAnimationFrame(find);
    return () => window.cancelAnimationFrame(frame);
    // `highlightRow` and `keepInView` read only refs; a new pending section is the trigger.
  }, [pendingSection]);

  useEffect(() => {
    // ⚠ An Escape something else already handled is not ours. Radix's dialogs,
    // menus and selects dismiss on a CAPTURE-phase listener and mark the event
    // with preventDefault(), not stopPropagation(), so this bubble-phase
    // listener still hears it: closing the Usage report with Escape also left
    // Settings for Home. `sidebar.tsx` and the Crew `DetailsPane` guard the
    // same way.
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing) {
        return;
      }
      onClose();
    };

    document.addEventListener('keydown', handleKeyDown);

    return () => {
      document.removeEventListener('keydown', handleKeyDown);
    };
  }, [onClose]);

  return (
    <MainPanelLayout removeTopPadding>
      <div className="flex min-h-0 flex-1 flex-col">
        <PageHeader title={settingsShellCopy.title} />
        <ScrollArea className="biorouter-scroll-fade-top flex-1" paddingX={1}>
          <ReadableContent size="chat" className="br-page-headroom br-rows-flat px-6 pb-5">
            <div className="br-settings-page">
              <AppSettingsSection sectionId={target?.sectionId} />
            </div>
          </ReadableContent>
        </ScrollArea>
      </div>
    </MainPanelLayout>
  );
}
