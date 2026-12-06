import { useId, useRef, useState, type FormEvent } from 'react';
import {
  deleteProviderProfile,
  upsertProviderProfile,
  type ProviderProfile,
  type ProviderProfileProvider,
} from '../../../../api';
import { errorMessage } from '../../../../utils/conversionUtils';
import { userActionHeaders } from '../../../../utils/userAction';
import { ModalShell } from '../../../ModalShell';
import { Button } from '../../../ui/button';
import { CopyField } from '../../../ui/copy-field';
import { Field } from '../../../ui/field';
import { Input } from '../../../ui/input';
import { SecretInput } from '../../../ui/secret-input';
import { HostManagedModelNote } from '../../../privacy/HostManagedModelNote';
import { SecureStorageNotice } from './subcomponents/SecureStorageNotice';
import { providerFieldName } from './subcomponents/forms/DefaultProviderSetupForm';

interface ProviderProfileDialogProps {
  provider: ProviderProfileProvider;
  providerName: string;
  initialProfile?: ProviderProfile;
  existingAliases: string[];
  available: boolean;
  hostManaged: boolean;
  onClose(): void;
  onChange(): void;
  onRemoved(): void;
  onCheck(selector: string): Promise<boolean>;
  onChoose(selector: string): void;
}

export function ProviderProfileDialog({
  provider,
  providerName,
  initialProfile,
  existingAliases,
  available,
  hostManaged,
  onClose,
  onChange,
  onRemoved,
  onCheck,
  onChoose,
}: ProviderProfileDialogProps) {
  const formId = useId();
  const [profile, setProfile] = useState(initialProfile);
  const [alias, setAlias] = useState(initialProfile?.alias ?? '');
  const [draft, setDraft] = useState<Record<string, string>>({});
  const [hasModelAccess, setHasModelAccess] = useState(available);
  const [error, setError] = useState<string>();
  const [aliasError, setAliasError] = useState<string>();
  const [removing, setRemoving] = useState(false);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);

  const loginCommand =
    profile && provider.native ? `biorouter models profile login ${profile.selector}` : null;
  const keys = provider.config_keys;
  const value = (name: string, secret: boolean) =>
    draft[name] ?? (secret ? '' : profile?.settings[name]) ?? '';
  const setValue = (name: string, text: string) => {
    setDraft((current) => ({ ...current, [name]: text }));
    setError(undefined);
  };

  const run = async (action: () => Promise<void>, failure: string) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError(undefined);
    try {
      await action();
    } catch (error) {
      setError(typeof error === 'string' ? error : errorMessage(error, failure));
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };

  const save = (event: FormEvent) => {
    event.preventDefault();
    if (hostManaged || (profile && Object.keys(draft).length === 0)) return;
    const profileAlias = alias.trim();
    if (!profile && existingAliases.includes(profileAlias)) {
      setAliasError('A profile with this name already exists.');
      return;
    }
    const values = Object.fromEntries(
      keys
        .filter(({ name, secret }) => name in draft && (!secret || draft[name].trim()))
        .map(({ name }) => [name, draft[name].trim()])
    );
    void run(async () => {
      const { data } = await upsertProviderProfile({
        body: { provider: provider.provider, alias: profileAlias, values },
        headers: await userActionHeaders(),
        throwOnError: true,
      });
      setProfile(data);
      setAlias(data.alias);
      setDraft({});
      onChange();
      const ready = await onCheck(data.selector);
      setHasModelAccess(ready);
      if (ready && !provider.native) {
        onChoose(data.selector);
      } else if (!ready && !provider.native) {
        setError('Profile saved. Check its settings and credentials before choosing a model.');
      }
    }, 'Could not save the provider profile.');
  };

  const remove = () => {
    if (!profile || hostManaged) return;
    void run(async () => {
      await deleteProviderProfile({
        path: { provider: profile.provider, alias: profile.alias },
        headers: await userActionHeaders(),
        throwOnError: true,
      });
      onRemoved();
      onClose();
    }, 'Could not remove the provider profile.');
  };

  const check = () => {
    if (!profile) return;
    void run(async () => {
      const ready = await onCheck(profile.selector);
      setHasModelAccess(ready);
      if (!ready) setError('The profile is still unavailable. Check its sign-in and settings.');
    }, 'Could not check profile sign-in.');
  };

  const configuredSecrets = profile?.configured_secrets ?? [];
  const editable = !busy && !hostManaged;
  const removalConsequence = provider.native
    ? 'This removes the profile from Biorouter. Its terminal sign-in files stay on the host.'
    : 'This removes the settings and credentials saved for this profile.';
  return (
    <ModalShell
      data-setting-id="elsewhere.providers"
      open
      onOpenChange={(open) => {
        if (!open && !busyRef.current) onClose();
      }}
      size="md"
      purpose="form"
      scrollBody
      title={
        removing
          ? `Remove ${profile?.selector}?`
          : profile
            ? `Configure ${providerName} · ${profile.alias}`
            : `Add ${providerName} profile`
      }
      titleClassName={removing ? 'text-text-danger' : undefined}
      subtitle={removing ? removalConsequence : undefined}
      footer={
        <div className="flex w-full flex-wrap items-center justify-end gap-2">
          {profile && !removing && !hostManaged && (
            <Button
              variant="ghost"
              className="mr-auto"
              disabled={busy}
              onClick={() => {
                setError(undefined);
                setRemoving(true);
              }}
            >
              Remove
            </Button>
          )}
          <Button
            variant="secondary"
            disabled={busy}
            onClick={() => {
              if (removing) {
                setRemoving(false);
                setError(undefined);
              } else {
                onClose();
              }
            }}
          >
            {hostManaged ? 'Close' : 'Cancel'}
          </Button>
          {removing ? (
            <Button variant="destructive" disabled={!editable} onClick={remove}>
              Remove profile
            </Button>
          ) : (
            <>
              {profile && !hasModelAccess && (
                <Button variant="secondary" disabled={busy} onClick={check}>
                  {provider.native ? 'Check sign-in' : 'Check profile'}
                </Button>
              )}
              {profile && hasModelAccess && !hostManaged && Object.keys(draft).length === 0 && (
                <Button disabled={busy} onClick={() => onChoose(profile.selector)}>
                  Choose model
                </Button>
              )}
              {!hostManaged && (!profile || Object.keys(draft).length > 0) && (
                <Button type="submit" form={formId} disabled={!editable}>
                  Save
                </Button>
              )}
            </>
          )}
        </div>
      }
    >
      {!removing && (
        <form id={formId} onSubmit={save} className="flex flex-col gap-3 py-3">
          {hostManaged && <HostManagedModelNote />}
          <Field
            id={`${formId}-alias`}
            label="Profile name"
            info={
              profile
                ? undefined
                : 'Use up to 64 lowercase letters, numbers, hyphens, or underscores. Start and end with a letter or number.'
            }
            required
            error={aliasError}
          >
            <Input
              machine
              required
              value={alias}
              placeholder="work"
              maxLength={64}
              disabled={Boolean(profile) || !editable}
              onChange={(event) => {
                setAlias(event.target.value);
                setAliasError(undefined);
                setError(undefined);
              }}
            />
          </Field>
          {keys.map((key) => {
            const label = providerFieldName(provider.provider, key.name);
            const saved = key.secret && configuredSecrets.includes(key.name);
            const props = {
              value: value(key.name, key.secret),
              placeholder: saved
                ? 'Saved · enter a new value to replace it'
                : (key.default ?? undefined),
              onChange: (event: React.ChangeEvent<HTMLInputElement>) =>
                setValue(key.name, event.target.value),
              disabled: !editable,
              required: key.required && !saved && !key.default,
            };
            return (
              <Field
                key={key.name}
                id={`${formId}-${key.name}`}
                label={label}
                required={props.required}
              >
                {key.secret ? (
                  <SecretInput revealLabel={label} {...props} />
                ) : (
                  <Input machine {...props} />
                )}
              </Field>
            );
          })}
          {keys.some((key) => key.secret) && <SecureStorageNotice />}
          {loginCommand && (
            <div className="space-y-1.5">
              <p className="text-supporting text-text-muted">
                Sign in from a terminal on the Biorouter host.
              </p>
              <CopyField value={loginCommand} label={loginCommand} />
            </div>
          )}
        </form>
      )}
      {error && (
        <p role="alert" className="py-2 text-supporting text-text-danger">
          {error}
        </p>
      )}
    </ModalShell>
  );
}
