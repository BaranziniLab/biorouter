import { useEffect, useId, useRef, useState, type FormEvent } from 'react';
import {
  checkProvider,
  deleteProviderProfile,
  getSetupFields,
  renameProviderAccount,
  upsertProviderProfile,
  type ConfigKey,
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
import {
  ACCOUNT_NAME_RULE,
  accountDisplayName,
  accountNameProblem,
  cleanAccountName,
} from '../accountName';
import { providerFieldName } from './subcomponents/forms/DefaultProviderSetupForm';
import {
  ProviderSetupFields,
  fieldDefault,
  fieldPlaceholder,
  isHostOwnedProviderField,
} from './subcomponents/forms/ProviderSetupFields';

interface ProviderProfileDialogProps {
  provider: ProviderProfileProvider;
  providerName: string;
  initialProfile?: ProviderProfile;
  /**
   * The names the provider's other accounts read by (an unnamed account by its alias) and its
   * main account's name. A name is unique per provider, so the field refuses these.
   */
  takenNames: string[];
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
  takenNames,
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
  const [name, setName] = useState(initialProfile?.name ?? '');
  const [draft, setDraft] = useState<Record<string, string>>({});
  const [hasModelAccess, setHasModelAccess] = useState(available);
  const [error, setError] = useState<string>();
  const [nameError, setNameError] = useState<string>();
  const [removing, setRemoving] = useState(false);
  const [busy, setBusy] = useState(false);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  // The candidate check could not reach the address: the next Save goes ahead without it.
  const [unreachable, setUnreachable] = useState(false);
  const busyRef = useRef(false);
  // The documented line for a field a second account asks differently ("A second account needs
  // its own key; ..."), from the daemon's one list of setup fields.
  const [difference, setDifference] = useState<string | null>(null);
  const target = initialProfile?.selector ?? provider.provider;
  const isNew = !initialProfile;
  useEffect(() => {
    let current = true;
    void (async () => {
      try {
        const { data } = await getSetupFields({
          path: { target },
          query: isNew ? { account: 'new' } : undefined,
          headers: await userActionHeaders(),
        });
        if (current) setDifference(data?.difference ?? null);
      } catch {
        // The line is a note: the form asks the same fields without it.
      }
    })();
    return () => {
      current = false;
    };
  }, [target, isNew]);

  const loginCommand =
    profile && provider.native ? `biorouter models profile login ${profile.selector}` : null;
  const keys = provider.config_keys;
  // A field the account has no value for shows the default the first setup shows. The default is
  // not saved (decision P-3): the account then follows the provider's own default.
  const value = (key: ConfigKey) =>
    draft[key.name] ?? (key.secret ? '' : (profile?.settings[key.name] ?? fieldDefault(key))) ?? '';
  const setValue = (name: string, text: string) => {
    setDraft((current) => ({ ...current, [name]: text }));
    setError(undefined);
    setUnreachable(false);
  };

  /**
   * The check the first setup runs before it saves, for this account: the daemon builds the
   * provider in the account's sealed candidate scope, so a field left empty reads this account's
   * own default and the key goes only to the address this dialog shows.
   */
  const checkCandidate = async (values: Record<string, string>) => {
    if (provider.native || unreachable) return;
    const { data } = await checkProvider({
      body: profile
        ? { provider: profile.selector, live: true, candidate: values }
        : { provider: provider.provider, live: true, candidate: values, account: 'new' },
      headers: await userActionHeaders(),
      throwOnError: true,
    });
    if (data?.unreachable) {
      setUnreachable(true);
      throw 'The address did not answer. Check it, or choose Save anyway.';
    }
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

  // The account as the pickers name it: "OpenAI (Lab)", or its alias until it is named.
  const accountName = (stored?: ProviderProfile) =>
    stored ? accountDisplayName(providerName, stored.name ?? stored.alias) : providerName;
  const typedName = cleanAccountName(name);
  // A saved account keeps its name until the field says otherwise; an empty field on an
  // unnamed account is no change.
  const nameChanged = profile ? typedName !== (profile.name ?? '') : true;
  const settingsChanged = Object.keys(draft).length > 0;

  const save = (event: FormEvent) => {
    event.preventDefault();
    if (hostManaged || (profile && !settingsChanged && !nameChanged)) return;
    if (nameChanged) {
      const problem = accountNameProblem(name, providerName, takenNames);
      if (problem) {
        setNameError(problem);
        return;
      }
    }
    const values = Object.fromEntries(
      keys
        .filter(({ name, secret }) => name in draft && (!secret || draft[name].trim()))
        .map(({ name }) => [name, draft[name].trim()])
    );
    if (profile && !settingsChanged) {
      // Only the name changed: the account id, its folder, its chats and the default and worker
      // settings stay as they were.
      void run(async () => {
        await renameProviderAccount({
          body: { target: profile.selector, name: typedName },
          headers: await userActionHeaders(),
          throwOnError: true,
        });
        setProfile({ ...profile, name: typedName });
        setName(typedName);
        onChange();
      }, 'Could not rename the account.');
      return;
    }
    void run(async () => {
      await checkCandidate(values);
      const { data } = await upsertProviderProfile({
        body: profile
          ? {
              provider: provider.provider,
              alias: profile.alias,
              ...(nameChanged ? { name: typedName } : {}),
              values,
            }
          : { provider: provider.provider, name: typedName, values },
        headers: await userActionHeaders(),
        throwOnError: true,
      });
      setProfile(data);
      setName(data.name ?? '');
      setDraft({});
      setUnreachable(false);
      onChange();
      const ready = await onCheck(data.selector);
      setHasModelAccess(ready);
      if (ready && !provider.native) {
        onChoose(data.selector);
      } else if (!ready && !provider.native) {
        setError('Account saved. Check its settings and credentials before choosing a model.');
      }
    }, 'Could not save the account.');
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
    }, 'Could not remove the account.');
  };

  const check = () => {
    if (!profile) return;
    void run(async () => {
      const ready = await onCheck(profile.selector);
      setHasModelAccess(ready);
      if (!ready) setError('The account is still unavailable. Check its sign-in and settings.');
    }, 'Could not check the account.');
  };

  const configuredSecrets = profile?.configured_secrets ?? [];
  const editable = !busy && !hostManaged;
  const removalConsequence = provider.native
    ? 'This removes the account from Biorouter. Its terminal sign-in files stay on the host.'
    : 'This removes the settings and credentials saved for this account.';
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
          ? `Remove ${accountName(profile)}?`
          : profile
            ? `Configure ${accountName(profile)}`
            : `Add ${providerName} account`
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
              Remove account
            </Button>
          ) : (
            <>
              {profile && !hasModelAccess && (
                <Button variant="secondary" disabled={busy} onClick={check}>
                  {provider.native ? 'Check sign-in' : 'Check account'}
                </Button>
              )}
              {profile && hasModelAccess && !hostManaged && !settingsChanged && !nameChanged && (
                <Button disabled={busy} onClick={() => onChoose(profile.selector)}>
                  Choose model
                </Button>
              )}
              {!hostManaged && (!profile || settingsChanged || nameChanged) && (
                <Button type="submit" form={formId} disabled={!editable}>
                  {unreachable ? 'Save anyway' : 'Save'}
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
            id={`${formId}-name`}
            label="Name"
            info={`${ACCOUNT_NAME_RULE} It tells this account apart in model pickers and in the chat.`}
            required={!profile || Boolean(profile.name)}
            error={nameError}
          >
            <Input
              required={!profile || Boolean(profile.name)}
              value={name}
              placeholder={profile ? profile.alias : 'Lab'}
              disabled={!editable}
              onChange={(event) => {
                setName(event.target.value);
                setNameError(undefined);
                setError(undefined);
              }}
            />
          </Field>
          <ProviderSetupFields
            keys={keys}
            fieldName={(key) => providerFieldName(provider.provider, key.name)}
            advancedOpen={advancedOpen}
            onAdvancedOpenChange={setAdvancedOpen}
            renderField={(key) => {
              const label = providerFieldName(provider.provider, key.name);
              const saved = key.secret && configuredSecrets.includes(key.name);
              const hostOwned = isHostOwnedProviderField(key);
              const props = {
                value: value(key),
                placeholder: saved
                  ? 'Saved · enter a new value to replace it'
                  : (fieldPlaceholder(key) ?? undefined),
                onChange: (event: React.ChangeEvent<HTMLInputElement>) =>
                  setValue(key.name, event.target.value),
                disabled: !editable || hostOwned,
                required: key.required && !saved && !key.default,
              };
              return (
                <Field
                  id={`${formId}-${key.name}`}
                  label={label}
                  info={`Saved as ${key.name}.`}
                  required={props.required}
                >
                  {key.secret ? (
                    <SecretInput revealLabel={label} {...props} />
                  ) : (
                    <Input machine {...props} />
                  )}
                </Field>
              );
            }}
          />
          {difference && <p className="text-supporting text-text-muted">{difference}</p>}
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
