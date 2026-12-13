import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import bundledExtensions from '../extensions/bundled-extensions.json';
import {
  CAPABILITIES,
  isCapabilityDefaultEnabled,
  isCapabilityExtension,
  yieldsToPersonsOwn,
} from './capabilities';

const expectedDefaults = {
  developer: true,
  computercontroller: true,
  browser: true,
  webdocuments: true,
  a2ui: true,
  code_execution: true,
  extensionmanager: true,
  skills: true,
  todo: true,
  memory: true,
  knowledge: true,
  agent_drafter: true,
  chatrecall: false,
  dictionary: true,
  workspace: true,
  crew: true,
  decisions: true,
  models: true,
  settings: true,
};

describe('capabilities', () => {
  it('classifies every shipped built-in and platform extension as a capability', () => {
    expect(
      Object.fromEntries(CAPABILITIES.map(({ key, defaultEnabled }) => [key, defaultEnabled]))
    ).toEqual(expectedDefaults);

    for (const extension of bundledExtensions) {
      expect(isCapabilityExtension(extension), extension.name).toBe(true);
      expect(isCapabilityDefaultEnabled(extension), extension.name).toBe(extension.enabled);
    }

    for (const name of [
      'todo',
      'chatrecall',
      'extensionmanager',
      'skills',
      'code_execution',
      'dictionary',
      'crew',
    ]) {
      expect(isCapabilityExtension({ name }), name).toBe(true);
    }
  });

  it('recognizes legacy renderer names only for a built-in or a bare reference', () => {
    const meta = CAPABILITIES.find((item) => item.key === 'a2ui')!;
    for (const name of ['Auto Visualiser', 'autovisualizer', 'a2ui']) {
      expect(isCapabilityExtension({ name, type: 'builtin' })).toBe(true);
      const custom = { name, type: 'stdio' };
      expect(isCapabilityExtension(custom)).toBe(false);
      expect(isCapabilityDefaultEnabled(custom)).toBe(false);
    }
    expect(yieldsToPersonsOwn(meta, [{ name: 'a2ui', type: 'stdio' }])).toBe(true);
    expect(yieldsToPersonsOwn(meta, [{ name: 'autovisualiser', type: 'builtin' }])).toBe(false);
  });

  it('is every platform extension the daemon registers', () => {
    // A platform extension missing here is listed among the person's installed extensions.
    const agents = join(process.cwd(), '..', '..', 'crates', 'biorouter', 'src', 'agents');
    const registry = readFileSync(join(agents, 'extension.rs'), 'utf8');
    const block = registry.slice(registry.indexOf('pub static PLATFORM_EXTENSIONS'));
    const modules = [
      ...block
        .slice(0, block.indexOf('\n);'))
        .matchAll(/name: (?:crate::agents::)?(\w+)::EXTENSION_NAME/g),
    ].map((match) => match[1]);
    expect(modules).toContain('decisions_extension');
    expect(modules.length).toBeGreaterThanOrEqual(8);
    // Registered before their hosts land, and kept out of the configuration until then, so
    // the person never sees them and they have no row yet (`NOT_YET_OFFERED` in
    // extension.rs). Read from the Rust list, so the pull request that turns one on, which
    // deletes its line there, must add its row here in the same change.
    const notYetOfferedStart = registry.indexOf('pub const NOT_YET_OFFERED');
    expect(notYetOfferedStart, 'NOT_YET_OFFERED is declared in extension.rs').toBeGreaterThan(-1);
    const notYetOfferedBlock = registry.slice(notYetOfferedStart);
    const notYetOffered = new Set(
      [
        ...notYetOfferedBlock
          .slice(0, notYetOfferedBlock.indexOf('];'))
          .matchAll(/(?:crate::agents::)?(\w+)::EXTENSION_NAME/g),
      ].map((match) => match[1])
    );
    for (const module of notYetOffered) {
      expect(modules, `${module} is registered`).toContain(module);
    }
    for (const module of modules) {
      const source = readFileSync(join(agents, `${module}.rs`), 'utf8');
      const name = source.match(/pub (?:static|const) EXTENSION_NAME: &str = "([^"]+)";/)?.[1];
      expect(name, module).toBeTruthy();
      expect(isCapabilityExtension({ name: name! }), name).toBe(!notYetOffered.has(module));
    }
  });

  // `settings` is the same: an extension of the person's own under that name keeps it.
  it('tells Settings from an extension of the person’s own named settings', () => {
    const settings = CAPABILITIES.find((capability) => capability.key === 'settings')!;
    expect(settings.defaultEnabled).toBe(true);
    expect(isCapabilityExtension({ name: 'settings' })).toBe(true);
    expect(isCapabilityExtension({ type: 'platform', name: 'settings' })).toBe(true);
    expect(isCapabilityExtension({ type: 'stdio', name: 'settings' })).toBe(false);
    expect(yieldsToPersonsOwn(settings, [{ type: 'stdio', name: 'settings' }])).toBe(true);
    expect(yieldsToPersonsOwn(settings, [{ type: 'platform', name: 'settings' }])).toBe(false);
  });

  // `models` is a word an extension may already be named. The daemon keeps such an entry as it is
  // and does not offer Model setup beside it (`inject_platform_extensions` in
  // config/extensions.rs), so the desktop tells the two apart by what the entry is.
  it('tells Model setup from an extension of the person’s own named models', () => {
    const models = CAPABILITIES.find((capability) => capability.key === 'models')!;
    const theirs = { type: 'stdio', name: 'models' };

    expect(isCapabilityExtension({ name: 'models' })).toBe(true);
    expect(isCapabilityExtension({ type: 'platform', name: 'models' })).toBe(true);
    expect(isCapabilityExtension(theirs)).toBe(false);
    // An entry the desktop only knows by a name that says the same key is still theirs.
    expect(isCapabilityExtension({ type: 'streamable_http', name: 'Models' })).toBe(false);

    expect(yieldsToPersonsOwn(models, [])).toBe(false);
    expect(yieldsToPersonsOwn(models, [{ type: 'platform', name: 'models' }])).toBe(false);
    expect(yieldsToPersonsOwn(models, [{ type: 'stdio', name: 'other' }])).toBe(false);
    expect(yieldsToPersonsOwn(models, [theirs])).toBe(true);

    // Theirs stored under the key with a name of its own shows no name that says the key. The
    // daemon then leaves the capability's own entry out of the configuration, and that is read.
    const configuration = [
      { type: 'platform', name: 'developer' },
      { type: 'stdio', name: 'My Models' },
    ];
    expect(yieldsToPersonsOwn(models, configuration)).toBe(false);
    expect(yieldsToPersonsOwn(models, configuration, configuration)).toBe(true);
    const offered = [...configuration, { type: 'platform', name: 'models' }];
    expect(yieldsToPersonsOwn(models, offered, offered)).toBe(false);
    // Nothing loaded yet is not a configuration without the capability.
    expect(yieldsToPersonsOwn(models, [], [])).toBe(false);
    // The rest keep the rule they had: their key is theirs whatever the entry is. Settings
    // tells the two apart the way Model setup does (its own test above).
    for (const capability of CAPABILITIES.filter(
      ({ key }) => key !== 'models' && key !== 'settings' && key !== 'a2ui'
    )) {
      const entry = { type: 'stdio', name: capability.key };
      expect(isCapabilityExtension(entry), capability.key).toBe(true);
      expect(yieldsToPersonsOwn(capability, [entry]), capability.key).toBe(false);
    }
  });

  it('the extension manager description names installing and deleting', () => {
    // The natural half-fix mentions installation and leaves out deletion — the
    // irreversible half, and the only reason this consent copy matters. Not an
    // equality check: the Rust-side description is a different sentence in a
    // different register, deliberately.
    const description = CAPABILITIES.find((c) => c.key === 'extensionmanager')?.description ?? '';
    expect(description).toMatch(/install/i);
    expect(description).toMatch(/delet/i);
  });
});
