import { useId, type ReactNode } from 'react';
import { Button } from '../../ui/button';
import { ConnectionBar } from '../channel';
import { OnboardingScreen } from '../onboarding';
import { workspaceTitle } from '../sidebar';
import { useCrew } from '../state/CrewControllerContext';
import { useLostDraftNote } from './ComposerNote';
import { layoutCopy } from './copy';

/** What `updates-paused` offers when there is no saved connection for the bar to retry. */
function UpdatesPaused() {
  const crew = useCrew();
  return (
    <div className="crew-frame-paused" data-testid="crew-updates-paused">
      <p>{layoutCopy.updatesPaused}</p>
      {!crew.connection && (
        <Button
          type="button"
          variant="secondary"
          size="sm"
          disabled={crew.isPending('refresh')}
          onClick={() => void crew.act('global', 'refresh', () => crew.refresh())}
        >
          {layoutCopy.tryAgain}
        </Button>
      )}
    </div>
  );
}

export function MainScreen({
  action,
  withBand,
  className,
}: {
  action?: ReactNode;
  withBand: boolean;
  className?: string;
}) {
  const crew = useCrew();
  const headingId = useId();
  const { screen } = crew;
  // A lost channel that was the team's last leaves no composer to hold its draft's note (QA M10).
  const lostNote = useLostDraftNote();
  const title =
    (crew.connection && workspaceTitle(crew.snapshot, crew.connections, crew.connectionId)) ||
    layoutCopy.crew;

  let content;
  switch (screen) {
    case 'loading':
    case 'checking':
      content = (
        <p className="crew-loading" role="status">
          {screen === 'loading' ? layoutCopy.loading : layoutCopy.loadingChannels}
        </p>
      );
      break;
    case 'updates-paused':
      content = <UpdatesPaused />;
      break;
    default:
      content = <OnboardingScreen />;
  }

  const heading = (
    <h1 id={headingId} className="sr-only">
      {title}
    </h1>
  );
  return (
    <section
      className={className ? `crew-frame-screen ${className}` : 'crew-frame-screen'}
      aria-labelledby={headingId}
      data-crew-screen={screen}
    >
      {withBand || action ? (
        <div className="crew-frame-band flex items-center justify-end pr-3">
          {heading}
          {action}
        </div>
      ) : (
        heading
      )}
      <ConnectionBar />
      {lostNote && (screen === 'no-channel' || screen === 'no-team') ? (
        <div className="crew-frame-lost-draft">{lostNote}</div>
      ) : null}
      <div className="crew-frame-screen-body">{content}</div>
    </section>
  );
}
