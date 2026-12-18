import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { render, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { client } from '../../api/client.gen';
import { resetPackageIconsForTests } from '../../utils/packageIcons';
import { ApplicationItem, ApplicationItemSkeleton } from '../applications/ApplicationsView';
import { TooltipProvider } from '../ui/Tooltip';
import { ENTITY_ICONS } from './entity-icons';
import { PackageIcon } from './PackageIcon';

const icon = {
  color: '#82508e',
  accents: ['#ad7208'],
  marks: [
    { d: 'M2 2L14 2L14 14L2 14Z', stroke: 0 },
    { d: 'M4 4L6 4L6 6L4 6Z', fill: 0 },
    { d: 'M6.85 8.1A1.4 1.4 0 1 1 9.65 8.1A1.4 1.4 0 1 1 6.85 8.1Z', fill: 1 },
  ],
};
const src = (path: string) => readFileSync(resolve(__dirname, '../..', path), 'utf8');

let answer: () => Response;
beforeEach(() => {
  answer = () =>
    Response.json({ revision: '1', skills: { own: icon, bad: { ...icon, color: 'red' } } });
  client.setConfig({ headers: { 'X-Secret-Key': 'test' } });
  vi.stubGlobal(
    'fetch',
    vi.fn(async () => answer())
  );
});
afterEach(() => {
  resetPackageIconsForTests();
  client.setConfig({ headers: { 'X-Secret-Key': null } });
  vi.unstubAllGlobals();
});

describe('PackageIcon', () => {
  it("draws a tile in the icon's colours, from its paths alone", async () => {
    const { container } = render(<PackageIcon kind="skill" id="own" size={36} className="slot" />);
    await waitFor(() => expect(container.querySelector('svg')).not.toBeNull());
    const tile = container.firstElementChild as HTMLElement;
    expect(tile).toHaveClass('br-package-icon', 'slot');
    expect(tile).toHaveAttribute('aria-hidden', 'true');
    expect(tile).toHaveAttribute('data-size', '36');
    expect(tile.style.getPropertyValue('--pi')).toBe('#82508e');
    expect(tile.style.getPropertyValue('--pi-a1')).toBe('#ad7208');
    expect(tile.style.getPropertyValue('--pi-a2')).toBe('');

    const svg = container.querySelector('svg') as SVGSVGElement;
    expect(svg).toHaveAttribute('viewBox', '0 0 16 16');
    const paths = [...svg.children];
    expect(paths.map((path) => path.tagName)).toEqual(['path', 'path', 'path']);
    expect(paths.map((path) => path.getAttribute('d'))).toEqual(icon.marks.map(({ d }) => d));
    expect(paths.map((path) => path.getAttribute('stroke'))).toEqual([
      'currentColor',
      'none',
      'none',
    ]);
    expect(paths.map((path) => path.getAttribute('fill'))).toEqual([
      'none',
      'currentColor',
      'currentColor',
    ]);
    expect(paths.map((path) => path.getAttribute('data-accent'))).toEqual([null, null, '1']);
  });

  it("draws a row mark in the row's ink, with no tile and no colour", async () => {
    const { container } = render(<PackageIcon kind="skill" id="own" size={16} className="slot" />);
    await waitFor(() => expect(container.querySelector('path')).not.toBeNull());
    const mark = container.firstElementChild as SVGElement;
    expect(mark.tagName).toBe('svg');
    expect(mark).toHaveClass('slot');
    expect(mark).toHaveAttribute('width', '16');
    expect(container.innerHTML).not.toMatch(/#[0-9a-f]{6}|--pi/);
  });

  it.each([
    ['skill', 'none'],
    ['skill', 'bad'],
    ['extension', 'none'],
    ['workflow', 'none'],
    ['application', 'none'],
  ] as const)('draws the plain %s mark for an item whose icon is %s', async (kind, id) => {
    const Plain = ENTITY_ICONS[kind];
    const plain = render(<Plain />).container.innerHTML;
    const { container } = render(<PackageIcon kind={kind} id={id} size={36} />);
    await waitFor(() => expect(container.querySelector('svg')).not.toBeNull());
    const tile = container.firstElementChild as HTMLElement;
    expect(tile.innerHTML).toBe(plain);
    expect(tile).not.toHaveAttribute('data-own');
    expect(tile.style).toHaveLength(0);
  });

  /**
   * No guess is drawn before the first answer, and a failure is not left empty: an older daemon's
   * 404 or a 500 draws the kind's plain mark, the same an item with no icon draws, and the icon an
   * answer brings later replaces it.
   */
  it.each([404, 500])(
    'draws the plain mark after a %i, and the icon once an answer brings it',
    async (status) => {
      let send: (response: Response) => void = () => {};
      vi.mocked(fetch).mockReturnValueOnce(new Promise((resolve) => (send = resolve)));
      const Plain = ENTITY_ICONS.extension;
      const plain = render(<Plain />).container.innerHTML;
      const { container } = render(<PackageIcon kind="extension" id="own" size={36} />);
      const place = container.firstElementChild as HTMLElement;
      await waitFor(() => expect(fetch).toHaveBeenCalledTimes(1));
      expect(container.childElementCount).toBe(1);
      expect(place).toBeEmptyDOMElement();
      expect(place).not.toBeVisible();

      send(new Response('', { status }));
      await waitFor(() => expect(container.querySelector('svg')).not.toBeNull());
      const tile = container.firstElementChild as HTMLElement;
      expect(tile).toHaveClass('br-package-icon');
      expect(tile).toHaveAttribute('data-size', '36');
      expect(tile).not.toHaveAttribute('data-own');
      expect(tile.innerHTML).toBe(plain);

      answer = () => Response.json({ revision: '1', extensions: { own: icon } });
      window.dispatchEvent(new Event('focus'));
      await waitFor(() => expect(container.querySelectorAll('path')).toHaveLength(3));
      expect(container.firstElementChild).toHaveAttribute('data-own');
    }
  );

  it.each([404, 500])('draws the plain row mark after a %i', async (status) => {
    answer = () => new Response('', { status });
    const Plain = ENTITY_ICONS.skill;
    const plain = render(<Plain className="slot" />).container.innerHTML;
    const { container } = render(<PackageIcon kind="skill" id="own" size={16} className="slot" />);
    await waitFor(() => expect(container.querySelector('svg')).not.toBeNull());
    expect(container.innerHTML).toBe(plain);
  });

  it.each([16, 36, 56] as const)(
    'keeps an empty place of %i px until the daemon answers for the item',
    async (size) => {
      vi.mocked(fetch).mockReturnValueOnce(new Promise(() => {}));
      const { container } = render(
        <PackageIcon kind="skill" id="own" size={size} className="slot" />
      );
      const place = container.firstElementChild as HTMLElement;
      expect(place).toHaveClass('slot');
      expect(place).toBeEmptyDOMElement();
      expect(place).not.toBeVisible();
      expect(place).toHaveStyle({ width: `${size}px`, height: `${size}px`, flex: 'none' });
    }
  );

  it("keeps an application row's place from the first frame, and its plain tile after an answer that fails", async () => {
    const app = { id: 'own', title: 'Own', description: '' } as Parameters<
      typeof ApplicationItem
    >[0]['app'];
    const nothing = () => {};
    const row = () => {
      const { container } = render(
        <TooltipProvider>
          <ApplicationItem
            app={app}
            onLaunch={nothing}
            onOpenConversation={nothing}
            onExport={nothing}
            onDelete={nothing}
          />
        </TooltipProvider>
      );
      return container.querySelector('[data-testid="app-row"]')!;
    };
    answer = () => new Response('', { status: 404 });
    const first = row();
    const place = first.firstElementChild;
    expect(place).toHaveStyle({ width: '36px', height: '36px', visibility: 'hidden' });
    // The title never moves: the place is held at the tile's size, and after a failure the tile
    // that takes it is the plain one, the same size.
    await waitFor(() => expect(first.firstElementChild).toHaveClass('br-package-icon'));
    expect(first.firstElementChild).toHaveAttribute('data-size', '36');
    expect(first.firstElementChild).not.toHaveAttribute('data-own');

    answer = () => Response.json({ revision: '1', applications: { own: icon } });
    window.dispatchEvent(new Event('focus'));
    await waitFor(() => expect(first.firstElementChild).toHaveAttribute('data-own'));
  });

  it('keeps the same place on a row that is still loading', () => {
    const { container } = render(<ApplicationItemSkeleton />);
    const [place, text] = [...container.firstElementChild!.children] as HTMLElement[];
    expect(place).toHaveAttribute('data-slot', 'skeleton');
    expect(place).toHaveStyle({ width: '36px', height: '36px' });
    expect(place).toHaveClass('shrink-0');
    expect(text).toContainElement(
      container.querySelectorAll('[data-slot="skeleton"]')[1] as HTMLElement
    );
  });
});

describe('what may draw it', () => {
  it('never turns an icon into markup, an image or an address', () => {
    for (const file of ['components/icons/PackageIcon.tsx', 'utils/packageIcons.ts'])
      expect(src(file), file).not.toMatch(/innerHTML=|dangerouslySet|<img|data:|url\(|DOMParser/);
  });

  /**
   * A maker chooses its icon, so a card that asks for a decision never draws one: it names the item
   * in words. These are the surfaces that ask.
   */
  it('keeps it off every card and prompt that asks for a decision', () => {
    for (const file of [
      'components/ToolCallConfirmation.tsx',
      'components/ToolCallPreview.tsx',
      'components/settings/permission/PermissionModal.tsx',
      'components/ElicitationRequest.tsx',
      'components/SecretRequestCard.tsx',
      'components/models/ModelStepCard.tsx',
      'components/crew/chat/CrewStepCard.tsx',
      'components/copilot/CopilotControl.tsx',
      'components/ExtensionInstallModal.tsx',
      'components/BrxtInstallModal.tsx',
    ])
      expect(src(file), file).not.toMatch(/PackageIcon|toolGlyph|library\/Artwork/);
  });
});
