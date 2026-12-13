import { toastError, toastWarning } from '../../toasts';

export function reviewHeldUpdate(heldId: string, name: string, version?: string) {
  toastWarning({
    title: `${name}${version ? ` ${version}` : ''} was not updated`,
    msg: 'This version has no lock file, so updating would resolve its packages instead of installing the versions its author pinned.',
    action: {
      label: 'Update anyway',
      onClick: async () => {
        const answer = await window.electron?.acceptUnpinnedExtensionUpdate?.(heldId);
        if (answer && 'error' in answer && !answer.reported) {
          toastError({ title: `Could not update ${name}`, msg: answer.error });
        }
      },
    },
  });
}
