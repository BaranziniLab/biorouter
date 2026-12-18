import * as React from 'react';
import { ChevronRight } from '../icons/app-icons';
import { Button } from '../ui/button';
import { Switch, type SwitchProps } from '../ui/switch';
import { LIBRARY_COPY as copy } from './copy';
import type { LibraryKind, SwitchState } from './types';
import './bundle-controls.css';

interface BundleSwitchProps extends Omit<SwitchProps, 'checked' | 'role'> {
  state: SwitchState;
  ref?: React.Ref<HTMLButtonElement>;
}

/**
 * The shared switch for a bundle, which can also say that some of its members are on: the thumb
 * stands in the middle. It is a checkbox to assistive tech, because a switch has no third state.
 * One press from the middle turns all of them on.
 */
export function BundleSwitch({ state, ...props }: BundleSwitchProps) {
  const some = state === 'some';
  return (
    <Switch
      {...props}
      checked={state === 'on'}
      role="checkbox"
      aria-checked={some ? 'mixed' : state === 'on'}
      {...(some && { 'data-some': '' })}
    />
  );
}

/** The button that opens a bundle's members in place. */
export function MembersButton({
  kind,
  name,
  count,
  open,
  controls,
  onOpenChange,
}: {
  kind: LibraryKind;
  name: string;
  count: number;
  open: boolean;
  /** The id of the list it opens. */
  controls: string;
  onOpenChange: (open: boolean) => void;
}) {
  return (
    <Button
      type="button"
      variant="ghost"
      shape="round"
      size="sm"
      className="br-members-button"
      aria-label={copy.showMembers(count, kind, name)}
      aria-expanded={open}
      aria-controls={controls}
      onClick={() => onOpenChange(!open)}
    >
      <ChevronRight aria-hidden />
    </Button>
  );
}
