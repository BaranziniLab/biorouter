import { useEffect, useId, useRef, useState } from 'react';
import { Button } from '../../ui/button';
import { SettingRow } from '../../ui/setting-row';
import { useConfig } from '../../ConfigContext';
import type { View, ViewOptions } from '../../../utils/navigationUtils';
import { HostManagedModelNote } from '../../privacy/HostManagedModelNote';
import { HOST_MANAGED_MODEL_REASON } from '../../privacy/hostManagedModelCopy';
import { useProvidersAreHostManaged } from '../../../utils/providerSetupAccess';
import { modelsDangerCopy } from '../models/copy';
import './reset.css';

interface ResetProviderSectionProps {
  setView?: (view: View, viewOptions?: ViewOptions) => void;
  reviewingData?: boolean;
  onOpen?: () => void;
  onBusyChange?: (busy: boolean) => void;
}

export default function ResetProviderSection({
  onBusyChange,
  reviewingData,
  onOpen,
}: ResetProviderSectionProps) {
  const { remove } = useConfig();
  const hostManaged = useProvidersAreHostManaged();
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const opener = useRef<HTMLButtonElement>(null);
  const id = useId();

  const close = () => {
    setConfirming(false);
    opener.current?.focus();
  };

  useEffect(() => {
    if (!confirming) return;
    if (hostManaged || reviewingData) {
      setConfirming(false);
      return;
    }
  }, [confirming, hostManaged, reviewingData]);

  const handleResetProvider = async () => {
    if (hostManaged || busy || !confirming) return;
    setBusy(true);
    onBusyChange?.(true);
    setError(undefined);
    let providerRemoved = false;
    try {
      await remove('BIOROUTER_PROVIDER', false);
      providerRemoved = true;
      await remove('BIOROUTER_MODEL', false);
      window.location.reload();
    } catch (cause) {
      const reason = cause instanceof Error ? cause.message : '';
      setError(
        (providerRemoved
          ? 'The provider was cleared, but the model could not be reset.'
          : 'The provider could not be reset.') + (reason ? ' ' + reason : '')
      );
      setBusy(false);
      onBusyChange?.(false);
    }
  };

  return (
    <div
      data-setting-id="elsewhere.reset_provider"
      onKeyDown={(event) => {
        if (
          event.key !== 'Escape' ||
          !confirming ||
          event.defaultPrevented ||
          event.nativeEvent.isComposing
        )
          return;
        event.preventDefault();
        event.stopPropagation();
        if (!busy) close();
      }}
    >
      <SettingRow
        data-setting-id="elsewhere.reset_provider"
        label={modelsDangerCopy.row}
        help={modelsDangerCopy.rowHelp}
      >
        <Button
          ref={opener}
          type="button"
          variant="critical"
          size="sm"
          aria-expanded={confirming}
          aria-controls={confirming ? id : undefined}
          onClick={() => {
            if (confirming) close();
            else {
              onOpen?.();
              setError(undefined);
              setConfirming(true);
            }
          }}
          disabled={hostManaged || busy}
          title={hostManaged ? HOST_MANAGED_MODEL_REASON : undefined}
        >
          {modelsDangerCopy.open}
        </Button>
      </SettingRow>
      <HostManagedModelNote className="mt-3" />
      {confirming && !hostManaged && (
        <ResetQuestion
          id={id}
          question={modelsDangerCopy.confirmTitle}
          consequence={modelsDangerCopy.rowHelp}
          busy={busy}
          error={error}
          onCancel={close}
        >
          <Button
            type="button"
            size="sm"
            variant="criticalFinal"
            disabled={busy}
            onClick={handleResetProvider}
          >
            {busy ? 'Resetting…' : modelsDangerCopy.confirm}
          </Button>
        </ResetQuestion>
      )}
    </div>
  );
}

export function ResetQuestion({
  id,
  question,
  consequence,
  error,
  busy = false,
  onCancel,
  children,
}: {
  id: string;
  question: string;
  consequence: string;
  error?: string;
  busy?: boolean;
  onCancel: () => void;
  children: React.ReactNode;
}) {
  const cancel = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!busy) cancel.current?.focus();
  }, [busy]);
  return (
    <div
      id={id}
      role="group"
      aria-busy={busy}
      aria-labelledby={`${id}-question`}
      aria-describedby={`${id}-consequence`}
      className="br-reset-confirm"
    >
      <div className="min-w-0 pt-1">
        <div id={`${id}-question`} className="text-label text-text-default">
          {question}
        </div>
        <div id={`${id}-consequence`} className="text-secondary text-text-muted">
          {consequence}
        </div>
        {error && (
          <div role="alert" className="text-secondary text-text-default">
            {error}
          </div>
        )}
      </div>
      <div className="flex flex-wrap justify-end gap-2">
        <Button
          ref={cancel}
          type="button"
          size="sm"
          variant="secondary"
          disabled={busy}
          onClick={onCancel}
        >
          {modelsDangerCopy.cancel}
        </Button>
        {children}
      </div>
    </div>
  );
}
