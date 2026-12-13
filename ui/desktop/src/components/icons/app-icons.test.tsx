import { render } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import {
  AlertCircle,
  ChatBubble,
  ChatBubblePrivate,
  CheckCircle,
  CheckCircle2,
  CircleDashed,
  CircleDotDashed,
  CircleHelp,
  CircleHelpIcon,
  CircleIcon,
  CircleX,
  Clock,
  Compass,
  Globe,
  Info,
  Lock,
  PauseCircle,
  StopCircle,
  Target,
} from './app-icons';

describe('registry line icons', () => {
  it('pins the same drawing properties on Lucide, custom and private glyphs', () => {
    const overrides = { strokeWidth: 3, stroke: 'red', color: 'red', absoluteStrokeWidth: true };
    for (const Icon of [Clock, Info, ChatBubble, ChatBubblePrivate]) {
      const { container } = render(<Icon {...overrides} />);
      const svg = container.querySelector('svg');
      expect(svg).toHaveAttribute('data-br-icon');
      expect(svg).toHaveAttribute('stroke-width', '1.25');
      expect(svg).toHaveAttribute('stroke', 'currentColor');
      expect(svg).toHaveAttribute('width', '16');
      expect(svg).toHaveAttribute('height', '16');
      expect(svg).toHaveAttribute('aria-hidden', 'true');
    }
  });

  it('frames statuses on the same square while keeping their inner symbols distinct', () => {
    const drawings = new Set<string>();
    for (const Icon of [
      Info,
      AlertCircle,
      CircleHelp,
      CircleX,
      CheckCircle,
      PauseCircle,
      StopCircle,
      CircleIcon,
    ]) {
      const { container } = render(<Icon role="img" aria-label="Status" />);
      const svg = container.querySelector('svg')!;
      expect(svg).toHaveAccessibleName('Status');
      expect(svg).not.toHaveAttribute('aria-hidden');
      expect(svg).toHaveAttribute('viewBox', '0 0 24 24');
      expect(svg.querySelector('circle')).toBeNull();
      expect(
        svg.firstElementChild?.matches('rect[x="3"][y="3"][width="18"][height="18"][rx="2"]')
      ).toBe(true);
      drawings.add(
        [...svg.children]
          .slice(1)
          .map((part) => part.outerHTML)
          .join('')
      );
    }
    expect(drawings.size).toBe(8);
    expect(CircleHelpIcon).toBe(CircleHelp);
    expect(CheckCircle2).toBe(CheckCircle);
  });

  it('draws the eight dashes and reserves the center square for the running state', () => {
    for (const Icon of [CircleDashed, CircleDotDashed]) {
      const { container } = render(<Icon />);
      expect([...container.querySelectorAll('path')].map((part) => part.getAttribute('d'))).toEqual(
        [
          'M3 7V3h4',
          'M17 3h4v4',
          'M21 17v4h-4',
          'M7 21H3v-4',
          'M10.5 3h3',
          'M21 10.5v3',
          'M13.5 21h-3',
          'M3 13.5v-3',
        ]
      );
      const center = container.querySelector(
        'rect[x="11"][y="11"][width="2"][height="2"][rx="0.5"]'
      );
      expect(!!center).toBe(Icon === CircleDotDashed);
      expect(container.querySelector('circle')).toBeNull();
    }
  });

  it('preserves circular objects and the privacy lock', () => {
    for (const Icon of [Clock, Globe, Target, Compass]) {
      const { container } = render(<Icon />);
      expect(container.querySelector('circle')).not.toBeNull();
    }
    const { container } = render(<Lock />);
    expect(container.querySelector('svg')).toHaveClass('lucide-lock');
    expect(container.querySelector('path')).not.toBeNull();
  });
});
