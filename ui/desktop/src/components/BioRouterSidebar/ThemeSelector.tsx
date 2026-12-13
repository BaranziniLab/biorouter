import { SegmentedControl, type SegmentedOption } from '../ui/segmented-control';
import { useTheme } from '../../contexts/ThemeContext';
import { appearanceCopy } from '../settings/app/copy';

type ThemePreference = 'light' | 'dark' | 'system';

export interface ThemeSelectorProps {
  id?: string;
  className?: string;
  /** Settings > Appearance > Mode names it through its row label (`SettingRow` passes these). */
  'aria-labelledby'?: string;
  'aria-describedby'?: string;
  'aria-label'?: string;
}

export default function ThemeSelector({
  id,
  className,
  'aria-labelledby': ariaLabelledBy,
  'aria-describedby': ariaDescribedBy,
  'aria-label': ariaLabel,
}: ThemeSelectorProps) {
  const { userThemePreference, setUserThemePreference } = useTheme();
  const options: SegmentedOption<ThemePreference>[] = [
    {
      value: 'light',
      label: appearanceCopy.themeOptions.light,
      testId: 'light-mode-button',
    },
    {
      value: 'dark',
      label: appearanceCopy.themeOptions.dark,
      testId: 'dark-mode-button',
    },
    {
      value: 'system',
      label: appearanceCopy.themeOptions.system,
      testId: 'system-mode-button',
    },
  ];

  return (
    <SegmentedControl<ThemePreference>
      id={id}
      className={className}
      fill
      options={options}
      value={userThemePreference}
      onValueChange={setUserThemePreference}
      aria-labelledby={ariaLabelledBy}
      aria-describedby={ariaDescribedBy}
      aria-label={ariaLabelledBy ? undefined : (ariaLabel ?? appearanceCopy.theme)}
    />
  );
}
