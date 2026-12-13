import { Users } from '../../icons/app-icons';
import { Button } from '../../ui/button';
import { EmptyState } from '../../ui/empty-state';
import { useCrew } from '../state/CrewControllerContext';
import { welcomeCopy } from './copy';
import { SetupScreen } from './parts';

/** Opening a workspace from a new computer signs in as the account without a new invitation. */
export function Welcome() {
  const { openDialog } = useCrew();
  return (
    <SetupScreen>
      <EmptyState
        compact
        className="crew-onboard-welcome"
        icon={Users}
        title={welcomeCopy.title}
        description={welcomeCopy.body}
        actions={
          <>
            <div className="crew-onboard-workspace-choices">
              <Button type="button" onClick={() => openDialog({ kind: 'join' })}>
                {welcomeCopy.join}
              </Button>
              <Button
                type="button"
                variant="secondary"
                onClick={() => openDialog({ kind: 'host' })}
              >
                {welcomeCopy.host}
              </Button>
            </div>
            <Button
              type="button"
              variant="link"
              className="crew-onboard-open-server"
              onClick={() => openDialog({ kind: 'open-workspace' })}
            >
              {welcomeCopy.open}
            </Button>
          </>
        }
      />
    </SetupScreen>
  );
}
