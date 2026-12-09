import React from 'react';
import type { ConfigKey } from '../../../../../../api';
import { Disclosure } from '../../../../../ui/disclosure';
import { isHostManagedConfigKey } from '../../../../../../utils/surface';
import { providersAreHostManaged } from '../../../../../../utils/providerSetupAccess';
import { isDestinationConfigKey } from '../../../../destinationConfigKeys';
import { providerSetupCopy } from '../../../copy';

/**
 * One list of setup fields, owned by the daemon (`providers/setup_fields.rs`). The first setup,
 * the Versa card and the account dialog all read a provider's fields, their defaults, their
 * placeholders and their places from it, so a second account asks exactly what the first setup
 * asks. The renderer keeps no table of its own: a default or a placeholder written here would be
 * a second source that drifts from the daemon's.
 */

export type SetupPlace = 'main' | 'advanced' | 'hidden';

type PlacedKey = Pick<ConfigKey, 'name' | 'required' | 'default'> & {
  place?: SetupPlace | null;
  placeholder?: string | null;
};

/**
 * Where a field sits: the daemon's `place` when it serves one, else the fold this form had before
 * the daemon placed fields (required above, everything else under Advanced), so an older daemon
 * renders as it always did.
 */
export function fieldPlace(key: PlacedKey): SetupPlace {
  return key.place ?? (key.required ? 'main' : 'advanced');
}

/** The value a field starts with when nothing is saved for it, or `null` when it starts empty. */
export function fieldDefault(key: { default?: string | null }): string | null {
  return key.default ?? null;
}

/** A hint for a value only the person knows. Shown in the empty field, never saved. */
export function fieldPlaceholder(key: { placeholder?: string | null }): string | null {
  return key.placeholder ?? null;
}

/**
 * The fields above the fold and the ones behind Advanced. A Hidden field is sealed for an account
 * but never asked, so it is in neither. When nothing is above the fold, every field shows open, as
 * the first setup always has.
 */
export function splitSetupFields<T extends PlacedKey>(keys: T[]): { main: T[]; advanced: T[] } {
  const shown = keys.filter((key) => fieldPlace(key) !== 'hidden');
  const main = shown.filter((key) => fieldPlace(key) === 'main');
  const advanced = shown.filter((key) => fieldPlace(key) !== 'main');
  return main.length === 0 ? { main: advanced, advanced: [] } : { main, advanced };
}

/**
 * W2-PRV-2, round 4. Is this field the host computer's in this renderer? In a browser served by
 * `biorouter serve` that the daemon has not admitted to provider setup (SD-18), a setting that
 * decides where the provider sends its requests and key cannot be changed: the daemon asks for a
 * proof of a person that such a browser cannot give. The field shows its value and is not
 * editable, and the submit handler leaves it out. An account's destination fields follow the same
 * rule as the first account's.
 */
export function isHostOwnedProviderField(parameter: { name: string; secret?: boolean }): boolean {
  return (
    !parameter.secret &&
    providersAreHostManaged() &&
    (isDestinationConfigKey(parameter.name) || isHostManagedConfigKey(parameter.name))
  );
}

interface ProviderSetupFieldsProps<T extends PlacedKey> {
  keys: T[];
  /** One field, with its label, input and any line under it. */
  renderField: (key: T) => React.ReactNode;
  /** A field's name in words, for the Advanced summary. */
  fieldName: (key: T) => string;
  advancedOpen: boolean;
  onAdvancedOpenChange: (open: boolean) => void;
  /** Shown when the provider asks nothing. */
  empty?: React.ReactNode;
}

/**
 * The fields above the fold, then the rest behind one "Advanced" disclosure summarised by their
 * labels ("Organization · Project · Timeout"), the one disclosure shape of the first-run path.
 */
export function ProviderSetupFields<T extends PlacedKey>({
  keys,
  renderField,
  fieldName,
  advancedOpen,
  onAdvancedOpenChange,
  empty = null,
}: ProviderSetupFieldsProps<T>) {
  const { main, advanced } = splitSetupFields(keys);
  if (main.length === 0 && advanced.length === 0) return <>{empty}</>;
  return (
    <>
      {main.map((key) => (
        <React.Fragment key={key.name}>{renderField(key)}</React.Fragment>
      ))}
      {advanced.length > 0 && (
        <Disclosure
          label={providerSetupCopy.advanced}
          summary={providerSetupCopy.advancedSummary(advanced.map(fieldName))}
          open={advancedOpen}
          onOpenChange={onAdvancedOpenChange}
        >
          <div className="flex flex-col gap-4">
            {advanced.map((key) => (
              <React.Fragment key={key.name}>{renderField(key)}</React.Fragment>
            ))}
          </div>
        </Disclosure>
      )}
    </>
  );
}
