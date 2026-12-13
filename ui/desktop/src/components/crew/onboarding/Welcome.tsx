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
        icon={Users}
        title={welcomeCopy.title}
        description={welcomeCopy.body}
        actions={
          <div className="flex flex-col items-center gap-2">
            <Button type="button" onClick={() => openDialog({ kind: 'join' })}>
              {welcomeCopy.join}
            </Button>
            <Button type="button" variant="secondary" onClick={() => openDialog({ kind: 'host' })}>
              {welcomeCopy.host}
            </Button>
            <Button
              type="button"
              variant="link"
              onClick={() => openDialog({ kind: 'open-workspace' })}
            >
              {welcomeCopy.open}
            </Button>
          </div>
        }
      />
    </SetupScreen>
  );
}
