import { describe, expect, it } from 'vitest';
import cases from '../../../../../crates/biorouter/src/agents/skill_choice_cases.json';
import {
  applyOptimistically,
  bundleCatalogEntryKey,
  bundleCountText,
  bundleMembers,
  CATALOG_CHANGED_EVENT,
  keptOffNotice,
  keptOffRows,
  machineWrite,
  movedChoicesNotice,
  nextEnabled,
  pickerBundles,
  resolveSkillKeys,
  skillCatalogToggleKey,
  standaloneSkills,
  type SkillCatalogBundleEntry,
} from './useSkillCatalog';
import { SKILLS_COPY } from './copy';
import type { CatalogBundle, CatalogSkill, CatalogView } from '../../api';

const state = (effective: boolean, machineEnabled = true) => ({
  machineEnabled,
  session: 'default' as const,
  sessionViaBundle: false,
  hiddenContext: false,
  effective,
});

const skill = (name: string, bundle: string | null, effective = true): CatalogSkill => ({
  name,
  description: '',
  slug: name,
  directory: `/skills/${name}`,
  sourceRoot: '/skills',
  source: { kind: 'biorouter', extension: null, label: 'Biorouter' },
  bundle,
  builtin: false,
  state: state(effective),
});

const bundle = (name: string, members: string[]): CatalogBundle => ({
  name,
  displayName: name,
  directory: `/skills/${name}`,
  sourceRoot: '/skills',
  source: { kind: 'biorouter', extension: null, label: 'Biorouter' },
  skills: members,
  package: null,
  builtin: false,
  state: state(true),
});

const view: CatalogView = {
  generation: 3,
  roots: [],
  skills: [skill('solo', null), skill('media-use', 'hyperframes'), skill('other', null)],
  bundles: [bundle('hyperframes', ['media-use'])],
};

describe('applyOptimistically', () => {
  it('moves only the entries the toggle named, and their bundle members', () => {
    const next = applyOptimistically(view, ['hyperframes'], false, true);
    expect(next.bundles[0].state.effective).toBe(false);
    expect(next.skills.find((s) => s.name === 'media-use')!.state.effective).toBe(false);
    expect(next.skills.find((s) => s.name === 'solo')!.state.effective).toBe(true);
    expect(next.skills.find((s) => s.name === 'other')!.state.effective).toBe(true);
  });

  /**
   * A per-chat toggle changes `workspace_skills/v1` and nothing else. Guessing
   * at `machineEnabled` here would have the interface claim, for one frame,
   * that a chat-scoped click had rewritten the machine-wide preference every
   * other chat and the CLI share.
   */
  it('never claims a per-chat toggle changed the machine-wide preference', () => {
    const next = applyOptimistically(view, ['solo'], false, true);
    const solo = next.skills.find((s) => s.name === 'solo')!;
    expect(solo.state.effective).toBe(false);
    expect(solo.state.machineEnabled).toBe(true);
  });

  it('does move the machine-wide answer when the toggle was machine-wide', () => {
    const next = applyOptimistically(view, ['solo'], false, false);
    const solo = next.skills.find((s) => s.name === 'solo')!;
    expect(solo.state.machineEnabled).toBe(false);
  });

  it('leaves the source catalog untouched, so a refusal can restore it', () => {
    const before = JSON.stringify(view);
    applyOptimistically(view, ['hyperframes', 'solo'], false, true);
    expect(JSON.stringify(view)).toBe(before);
  });

  it('keeps a same-named bundle toggle shared across physical roots', () => {
    const duplicate = {
      ...view,
      bundles: [
        bundle('pack', ['alpha']),
        { ...bundle('pack', ['beta']), sourceRoot: '/project/.biorouter/skills' },
      ],
    };

    const next = applyOptimistically(duplicate, ['pack'], false, true);
    expect(next.bundles.map((entry) => entry.state.effective)).toEqual([false, false]);
  });
});

describe('same-named bundle identities', () => {
  it('uses distinct physical row keys but keeps one shared toggle key', () => {
    const first = bundle('pack', ['alpha']);
    const second = {
      ...bundle('pack', ['beta']),
      sourceRoot: '/project/.biorouter/skills',
    };

    expect(bundleCatalogEntryKey(first)).not.toBe(bundleCatalogEntryKey(second));
    expect(
      [first, second].map((entry) =>
        skillCatalogToggleKey({
          kind: 'bundle',
          key: bundleCatalogEntryKey(entry),
          bundle: entry,
          enabled: true,
        })
      )
    ).toEqual(['pack', 'pack']);
  });
});

/** A folder bundle whose router has the bundle's own name, as the daemon sends one. */
const KIT = ['kit', 'kit-a', 'kit-b'];
const kitView = (on: string[]): CatalogView => ({
  generation: 1,
  roots: [],
  skills: [
    skill('solo', null),
    ...KIT.map((name) => ({
      ...skill(name, 'kit', on.includes(name)),
      choice: name === 'kit' ? 'kit/kit' : name,
    })),
  ],
  bundles: [
    {
      ...bundle('kit', KIT),
      choice: 'kit',
      switchState: on.length === 0 ? 'off' : on.length === KIT.length ? 'on' : 'some',
    },
  ],
});

const effective = (next: CatalogView) =>
  Object.fromEntries(next.skills.map((s) => [s.name, s.state.effective]));

const row = (from: CatalogView): SkillCatalogBundleEntry => ({
  kind: 'bundle',
  key: 'kit',
  bundle: from.bundles[0],
  enabled: from.bundles[0].switchState !== 'off',
  members: bundleMembers(from, from.bundles[0]).map((member) => ({
    kind: 'single',
    key: member.name,
    skill: member,
    enabled: member.state.effective,
  })),
});

describe('a bundle and its members', () => {
  it('switches the router alone, not the bundle that shares its name', () => {
    const next = applyOptimistically(kitView(KIT), ['kit/kit'], false, true);
    expect(effective(next)).toEqual({ solo: true, kit: false, 'kit-a': true, 'kit-b': true });
    expect(next.bundles[0].switchState).toBe('some');
  });

  it('moves every member with the bundle, and the bundle with its last member', () => {
    const off = applyOptimistically(kitView(['kit-a']), ['kit'], false, true);
    expect(effective(off)).toEqual({ solo: true, kit: false, 'kit-a': false, 'kit-b': false });
    expect(off.bundles[0].switchState).toBe('off');

    const last = applyOptimistically(kitView(['kit-a']), ['kit-a'], false, true);
    expect(last.bundles[0].switchState).toBe('off');
    const all = applyOptimistically(kitView(['kit', 'kit-a']), ['kit-b'], true, true);
    expect(all.bundles[0].switchState).toBe('on');
  });

  it('counts the members that are on, and one click from some turns the rest on', () => {
    expect(bundleCountText(row(kitView(KIT)))).toBe('3 skills');
    expect(bundleCountText(row(kitView(['kit-a'])))).toBe('1 of 3 on');
    expect(bundleCountText(row(kitView([])))).toBe('3 skills');
    expect([KIT, ['kit-a'], []].map((on) => nextEnabled(row(kitView(on))))).toEqual([
      false,
      true,
      true,
    ]);
  });

  it('takes members by root and bundle, in the catalog order, without old names', () => {
    const from = kitView(KIT);
    const other = { ...skill('kit-z', 'kit'), sourceRoot: '/project/.claude/skills' };
    const stub = { ...skill('kit-0', 'kit'), replacement: 'kit-a' };
    expect(
      bundleMembers({ skills: [other, stub, ...from.skills].reverse() }, from.bundles[0]).map(
        (member) => member.name
      )
    ).toEqual(KIT);
  });
});

/**
 * The daemon's CLI and this window write one file. Both run these cases, so neither can start
 * writing it another way.
 */
describe('what a switch for all chats writes', () => {
  const ids = [...new Set(cases.skills.flatMap((s) => (s.bundle ? [s.bundle] : [])))];
  const shared: CatalogView = {
    generation: 1,
    roots: [],
    skills: cases.skills.map((s) => ({
      ...skill(s.name, s.bundle),
      choice: !s.links && s.bundle === s.name ? `${s.bundle}/${s.name}` : s.name,
    })),
    bundles: ids.map((id) => {
      const members = cases.skills.filter((s) => s.bundle === id);
      return {
        ...bundle(
          id,
          members.map((s) => s.name)
        ),
        choice: members[0].links ? `${id}/` : id,
      };
    }),
  };

  it.each(cases.machine)('$case', ({ disabled, target, on, expect: written }) => {
    expect(machineWrite(shared, disabled, target, on)).toEqual(written);
  });
});

describe('CATALOG_CHANGED_EVENT', () => {
  it('is the name worktree 4 publishes', () => {
    expect(CATALOG_CHANGED_EVENT).toBe('catalog:changed');
  });
});

/**
 * ⚠ **A Context that is a BUNDLE has to be filtered as a bundle.** Every
 * Context filter used to test a skill's own `name`, and a bundle row carries
 * none of its members' names — so promoting the knowledge skills to a bundle
 * put a row back into the composer picker, the `@`-mention list and the
 * workflow resource picker at once, with `activeCount` up by one to match.
 *
 * The composer one is the dangerous one: its rows feed "Enable all", which
 * writes `skills-config.json`, and `handle_load_skill` refuses anything listed
 * there — while the system prompt asks for `about-biorouter` on every turn.
 * That is the failure `contexts.ts` was written to make impossible.
 */
describe('Context bundles are not picker rows', () => {
  const contextView: CatalogView = {
    generation: 1,
    roots: [],
    skills: [
      skill('solo', null),
      skill('media-use', 'hyperframes'),
      skill('knowledge-lint', 'knowledge-bases'),
      skill('update-soul', 'knowledge-bases'),
    ],
    bundles: [
      bundle('hyperframes', ['media-use']),
      bundle('knowledge-bases', ['knowledge-lint', 'update-soul']),
    ],
  };

  it('drops the Context bundle and keeps an installed package', () => {
    expect(pickerBundles(contextView).map((b) => b.name)).toEqual(['hyperframes']);
  });

  /**
   * The members were already excluded by the `!skill.bundle` clause, so this
   * would pass with the Context filter deleted. It is here to pin that the two
   * clauses agree: nothing about the knowledge bundle reaches a skill row.
   */
  it('drops the Context bundle members from the standalone list', () => {
    expect(standaloneSkills(contextView).map((s) => s.name)).toEqual(['solo']);
  });

  /**
   * ⚠ **A member that reaches the renderer WITHOUT its bundle is not covered,
   * and this pins that rather than pretending otherwise.**
   *
   * It is reachable: the migration logs-and-continues if it cannot move a flat
   * directory, discovery keys by frontmatter name so the flat copy can win the
   * race, and a project-local `.claude/skills/knowledge-lint` shadows the
   * bundled one outright (project roots sort last in `roots()`).
   *
   * `isContextSkill('knowledge-lint', null)` is `CONTEXT_IDS.has('knowledge-lint')`,
   * which is false — the Context row names the BUNDLE. So such a skill is a
   * standalone picker row with the Knowledge switch showing off. An earlier
   * draft of this test asserted the opposite and passed, because its fixture
   * was a skill NAMED `knowledge-bases`, which no code path produces.
   *
   * The fix belongs in the migration, not in a name-matching special case here:
   * a stray copy that shadows the bundled one is a *different* skill on disk
   * and the renderer cannot tell. Asserted so the gap is visible and a future
   * change to it is deliberate.
   */
  it('cannot cover a member that arrives without its bundle', () => {
    const stray: CatalogView = {
      ...contextView,
      skills: [skill('solo', null), skill('knowledge-lint', null)],
      bundles: [],
    };
    expect(standaloneSkills(stray).map((s) => s.name)).toEqual(['solo', 'knowledge-lint']);
  });
});

/**
 * J-P06: `viz-old-tracks` was merged into `viz-new-tracks`; its folder holds a
 * redirect stub the daemon reports with `replacement`.
 */
describe('superseded skill names', () => {
  const stub = (carried: CatalogSkill['carried'] = []): CatalogSkill => ({
    ...skill('viz-old-tracks', 'viz'),
    supersededBy: 'viz/viz-new-tracks',
    replacement: 'viz-new-tracks',
    carried,
  });
  const moved = (carried?: CatalogSkill['carried']): CatalogView => ({
    ...view,
    skills: [...view.skills, skill('viz-new-tracks', 'viz'), stub(carried)],
  });

  it('saves a switch named by the old name under its replacement', () => {
    expect(resolveSkillKeys(moved(), ['viz-old-tracks'], false)).toEqual({
      keys: ['viz-new-tracks'],
      cleared: [],
    });
  });

  /**
   * The machine-wide trap: `disabled[]` still listing the old name would keep
   * the replacement off after its own switch was turned on.
   */
  it('clears the old names when the replacement is switched on machine-wide', () => {
    expect(resolveSkillKeys(moved(), ['viz-new-tracks'], true)).toEqual({
      keys: ['viz-new-tracks'],
      cleared: ['viz-old-tracks'],
    });
    expect(resolveSkillKeys(moved(), ['solo'], true)).toEqual({ keys: ['solo'], cleared: [] });
  });

  it('says in one line when a saved choice was carried, and only then', () => {
    expect(movedChoicesNotice(moved())).toBeNull();
    expect(movedChoicesNotice(moved(['sessionRemoved']))).toBe(
      SKILLS_COPY.movedChoices([['viz-old-tracks', 'viz-new-tracks']])
    );
  });
});

/**
 * J-P06: `ggplot-visualization` replaced a component of `data-visualization`, and that bundle is
 * switched off for new chats, which keeps the replacement off there too. Its own switch cannot
 * clear that, so the line names the bundle, by the name the list shows it under.
 */
describe('a skill an old bundle keeps off', () => {
  const kept: CatalogView = {
    ...view,
    skills: [
      ...view.skills,
      { ...skill('ggplot-visualization', null, false), keptOffBy: ['data-visualization'] },
      {
        ...skill('data-visualization-ggplot2-fundamentals', 'data-visualization', false),
        supersededBy: 'ggplot-visualization',
        replacement: 'ggplot-visualization',
        carried: ['machineBundleDisabled'],
        keptOffBy: ['data-visualization'],
      },
    ],
    bundles: [
      ...view.bundles,
      { ...bundle('data-visualization', []), displayName: 'Data visualization' },
    ],
  };

  it('names the skill and the bundle in one line, once, and not the old row', () => {
    expect(keptOffRows(kept)).toEqual([['ggplot-visualization', ['Data visualization']]]);
    expect(keptOffNotice(kept)).toBe(
      'ggplot-visualization stays off while the Data visualization bundle is off.'
    );
    expect(keptOffNotice(view)).toBeNull();
  });

  it('limits the rows to the ones a switch named', () => {
    expect(keptOffRows(kept, new Set(['solo']))).toEqual([]);
    expect(keptOffRows(kept, new Set(['ggplot-visualization']))).toHaveLength(1);
  });

  it('groups skills one bundle keeps off, and names a bundle row too', () => {
    expect(
      SKILLS_COPY.keptOff([
        ['ggplot-visualization', ['Data visualization']],
        ['python-visualization', ['Data visualization']],
        ['systems', ['a', 'b']],
      ])
    ).toBe(
      'ggplot-visualization and python-visualization stay off while the Data visualization ' +
        'bundle is off. systems stays off while the a and b bundles are off.'
    );
  });
});
