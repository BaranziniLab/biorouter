import { ConfigureSettingsButton, SetUpProviderButton, UseProviderButton } from './CardButtons';
import { ProviderDetails } from '../../../../../api';
import { catalogCopy } from '../../copy';

// can define other optional callbacks as needed
interface CardButtonsProps {
  provider: ProviderDetails;
  isOnboardingPage: boolean;
  onConfigure: (provider: ProviderDetails) => void;
  onLaunch: (provider: ProviderDetails) => void;
  /** The id of the row's full description, so the button is described by it (FR-R1-9). */
  describedBy?: string;
  /** The row is not set up: its action is the resting **Set up** (`ProviderCard`). */
  setUp?: boolean;
}

/**
 * A provider row's one action. The visible word is short ("Set up", "Configure", "Use"); the
 * accessible name carries the row, so a list of twenty rows is not twenty buttons called
 * "Configure". A tooltip that only repeated that name was dropped: the row already says whose it is.
 */
export default function DefaultCardButtons({
  provider,
  isOnboardingPage,
  onLaunch,
  onConfigure,
  describedBy,
  setUp = false,
}: CardButtonsProps) {
  const name = provider.metadata.display_name || provider.name;
  if (setUp) {
    return (
      <SetUpProviderButton
        aria-label={catalogCopy.setUpRow(name)}
        aria-describedby={describedBy}
        data-testid={`provider-set-up-${provider.name.toLowerCase()}`}
        onClick={(e) => {
          e.stopPropagation();
          onConfigure(provider);
        }}
      />
    );
  }
  // A configured provider on the onboarding page is used, with the verb the open panels use ("Use
  // Claude Code"); every other row that is set up is configured.
  if (provider.is_configured && isOnboardingPage) {
    return (
      <UseProviderButton
        aria-label={catalogCopy.useRow(name)}
        aria-describedby={describedBy}
        onClick={(e) => {
          e.stopPropagation();
          onLaunch(provider);
        }}
      />
    );
  }
  return (
    <ConfigureSettingsButton
      aria-label={catalogCopy.configureRow(name)}
      aria-describedby={describedBy}
      onClick={(e) => {
        e.stopPropagation();
        onConfigure(provider);
      }}
    />
  );
}
