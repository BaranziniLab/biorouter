import type { CatalogBundle, CatalogSkill, CatalogView } from '../../api';

/** A links bundle as the daemon sends it: six skills in one folder, each linked from a root. */
const NAME = 'wanjun-writing-skills';
const ROOT = '/home/tester/.claude/skills';
const HOME = { kind: 'claudeHome', extension: null, label: 'Claude' } as const;

export const WRITING_SKILLS: ReadonlyArray<[name: string, description: string]> = [
  [
    NAME,
    "Wanjun Gu's shared writing voice and the router for the five mode skills: wanjun-email-style (emails), wanjun-manuscript-review (peer review), wanjun-manuscript-writing (papers), wanjun-figure-style (figures), and wanjun-slide-style (slides and talks).",
  ],
  [
    'wanjun-email-style',
    "Write or rewrite emails in Wanjun Gu's own voice. Use when asked to draft, reply to, edit or shorten an email.",
  ],
  [
    'wanjun-figure-style',
    "Make, restyle, revise, or check scientific figures so they look like Wanjun Gu's own.",
  ],
  [
    'wanjun-manuscript-review',
    "Write journal peer-review reports in Wanjun Gu's reviewing format, voice and priorities.",
  ],
  [
    'wanjun-manuscript-writing',
    "Write or edit scientific papers in Wanjun Gu's own voice and structure: abstract, methods, results, figure legends.",
  ],
  [
    'wanjun-slide-style',
    "Make, restyle, or check slides, decks, talks, posters, and pitch decks so they look and read like Wanjun Gu's own.",
  ],
];

const state = (effective: boolean): CatalogSkill['state'] => ({
  machineEnabled: effective,
  session: 'default',
  sessionViaBundle: false,
  hiddenContext: false,
  effective,
});

/** The writing bundle and its six skills, all on but those named. */
export function writingBundle(
  off: readonly string[] = [],
  more: Partial<CatalogBundle> = {}
): Pick<CatalogView, 'skills' | 'bundles'> {
  const on = WRITING_SKILLS.filter(([name]) => !off.includes(name)).length;
  return {
    bundles: [
      {
        name: NAME,
        displayName: NAME,
        description: WRITING_SKILLS[0][1],
        directory: '/home/tester/Desktop/' + NAME,
        sourceRoot: ROOT,
        source: HOME,
        skills: WRITING_SKILLS.map(([name]) => name),
        package: null,
        choice: NAME + '/',
        switchState: on === 0 ? 'off' : on === WRITING_SKILLS.length ? 'on' : 'some',
        removal: 'none',
        builtin: false,
        state: state(on > 0),
        ...more,
      },
    ],
    skills: WRITING_SKILLS.map(([name, description]) => ({
      name,
      description,
      bundle: NAME,
      slug: name,
      directory: `${ROOT}/${name}`,
      sourceRoot: ROOT,
      source: HOME,
      choice: name,
      slash: '/' + name,
      removal: 'none',
      builtin: false,
      state: state(!off.includes(name)),
    })),
  };
}
