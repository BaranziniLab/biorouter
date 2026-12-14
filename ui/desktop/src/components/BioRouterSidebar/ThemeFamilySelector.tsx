import { GENERATED_THEMES, THEME_FAMILY_IDS } from '../../styles/themes.generated';
import { useTheme } from '../../contexts/ThemeContext';
import { appearanceCopy } from '../settings/app/copy';
import { Check } from '../icons/app-icons';
import { cn } from '../../utils';

export interface ThemeFamilySelectorProps {
  id?: string;
  className?: string;
  'aria-labelledby'?: string;
  'aria-describedby'?: string;
  'aria-label'?: string;
}

export default function ThemeFamilySelector({
  id,
  className,
  'aria-labelledby': ariaLabelledBy,
  'aria-describedby': ariaDescribedBy,
  'aria-label': ariaLabel,
}: ThemeFamilySelectorProps) {
  const { themeFamily, setThemeFamily, resolvedTheme } = useTheme();
  return (
    <div
      id={id}
      role="radiogroup"
      className={cn('br-theme-tiles', className)}
      aria-labelledby={ariaLabelledBy}
      aria-describedby={ariaDescribedBy}
      aria-label={ariaLabelledBy ? undefined : (ariaLabel ?? appearanceCopy.palette)}
    >
      {THEME_FAMILY_IDS.map((family, index) => {
        const theme = GENERATED_THEMES[family];
        const { foreground, accent } = theme[resolvedTheme].surface;
        const selected = family === themeFamily;
        return (
          <button
            key={family}
            type="button"
            role="radio"
            aria-checked={selected}
            tabIndex={selected ? 0 : -1}
            data-testid={`theme-family-${family}-button`}
            className="br-theme-tile"
            onClick={() => {
              if (!selected) setThemeFamily(family);
            }}
            onKeyDown={(event) => {
              if (event.altKey || event.metaKey || event.ctrlKey) return;
              const count = THEME_FAMILY_IDS.length;
              const positions: Record<string, number> = {
                ArrowLeft: (index + count - 1) % count,
                ArrowUp: (index + count - 1) % count,
                ArrowRight: (index + 1) % count,
                ArrowDown: (index + 1) % count,
                Home: 0,
                End: count - 1,
              };
              const next = positions[event.key];
              if (typeof next !== 'number') return;
              event.preventDefault();
              const group = event.currentTarget.parentElement;
              group?.querySelectorAll<HTMLButtonElement>('[role="radio"]')[next]?.focus();
              if (index !== next) setThemeFamily(THEME_FAMILY_IDS[next]);
            }}
          >
            <span
              className="br-theme-swatch"
              aria-hidden="true"
              style={{ '--tile-ink': foreground, '--tile-accent': accent } as React.CSSProperties}
            />
            <span>
              {theme.label}
              {family === 'alma-mater' && <span className="br-theme-note"> UCSF</span>}
            </span>
            <Check aria-hidden size={16} />
          </button>
        );
      })}
    </div>
  );
}
