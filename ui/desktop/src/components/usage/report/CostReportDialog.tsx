import { useInRouterContext } from 'react-router-dom';
import { useNavigation } from '../../../hooks/useNavigation';
import { ModalShell } from '../../ModalShell';
import { CostReport, type CostReportProps } from './CostReport';
import { costReportCopy as copy } from './copy';

export interface CostReportDialogProps extends CostReportProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

/**
 * The usage and cost report in the app's XL dialog (800px): opened from Settings > Usage and cost
 * and from Home's usage card. The body scrolls inside the dialog, so a long table never pushes the
 * period control off screen. A chat row opens its chat, closing the dialog first; outside the
 * app's router (a test, a harness) the rows are plain names.
 */
export function CostReportDialog(props: CostReportDialogProps) {
  return useInRouterContext() && !props.onOpenChat ? (
    <RoutedDialog {...props} />
  ) : (
    <Dialog {...props} />
  );
}

function RoutedDialog(props: CostReportDialogProps) {
  const setView = useNavigation();
  return (
    <Dialog
      {...props}
      onOpenChat={(sessionId) =>
        setView('pair', { disableAnimation: true, resumeSessionId: sessionId })
      }
    />
  );
}

function Dialog({ open, onOpenChange, onOpenChat, ...report }: CostReportDialogProps) {
  return (
    <ModalShell
      data-setting-exempt="the usage and cost report"
      open={open}
      onOpenChange={onOpenChange}
      size="xl"
      title={copy.title}
      scrollBody
      testId="cost-report-dialog"
    >
      {open ? (
        <CostReport
          {...report}
          onOpenChat={
            onOpenChat
              ? (sessionId) => {
                  onOpenChange(false);
                  onOpenChat(sessionId);
                }
              : undefined
          }
        />
      ) : null}
    </ModalShell>
  );
}
