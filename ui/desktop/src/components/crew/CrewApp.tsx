import { useLayoutEffect, useRef } from 'react';
import { useSearchParams } from 'react-router-dom';
import { useSidebar } from '../ui/sidebar';
import { useCrewColumn } from './CrewColumnSlot';
import { CapabilityDefault } from '../settings/capabilities/CapabilitiesSection';
import { isBrowserSurface } from '../../utils/surface';
import { CrewNeedsDesktop } from './CrewNeedsDesktop';
import { CrewLayout } from './layout/CrewLayout';
import { CrewControllerProvider } from './state/CrewControllerContext';
import { useCrewPageSignal } from './state/crewTryNow';
import { useCrewController } from './state/useCrewController';
import type { CrewControllerOptions } from './state/types';

/**
 * The new layout's controller options: Sign in opens by itself when a connect the person started
 * finds the server wants a password or a code, and a refresh keeps a presentation-only copy of the
 * last verified view so re-verifying never blanks the page.
 */
export const CREW_APP_OPTIONS: Readonly<CrewControllerOptions> = {
  autoOpenSignIn: true,
  keepLastVerifiedView: true,
};

/**
 * The `/crew` route: the redesigned Crew layout over the one Crew controller.
 *
 * It is `CrewView` with `layout={CrewLayout}` and these options, written out so the route's root
 * names its layout and options in one place. `CrewView` stays as the controller root the test
 * harnesses mount around layouts of their own.
 *
 * The old layout (`crew/legacy/`) and its global stylesheet (`crew/crew.css`) are deleted, and
 * `integration/legacyStylesheet.test.ts` keeps them that way: it fails if either path exists
 * again or if any source file imports or mocks them.
 *
 * In a browser opened with `biorouter serve` it shows the new-chat setting and why Crew needs the desktop app
 * (`CrewNeedsDesktop`, CROSSCUT-5): the daemon there refuses every Crew request, so the controller
 * is not mounted and nothing asks it.
 */
export default function CrewApp() {
  if (isBrowserSurface())
    return <CrewNeedsDesktop action={<CapabilityDefault capability="crew" />} />;
  return <CrewDesktopApp />;
}

function RevealCrewDefault() {
  const { setOpen } = useSidebar();
  const revealed = useRef(false);
  useLayoutEffect(() => {
    if (revealed.current) return;
    revealed.current = true;
    setOpen(true);
  }, [setOpen]);
  return null;
}

function CrewDesktopApp() {
  const [params] = useSearchParams();
  const column = useCrewColumn();
  const controller = useCrewController(CREW_APP_OPTIONS);
  useCrewPageSignal();
  return (
    <CrewControllerProvider controller={controller}>
      {column && controller.connection && params.get('section') === 'crewCapability' && (
        <RevealCrewDefault />
      )}
      <CrewLayout action={<CapabilityDefault capability="crew" />} />
    </CrewControllerProvider>
  );
}
