import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { act, cleanup, render } from '@testing-library/react';
import { createElement } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { client } from '../api/client.gen';
import { ENTITY_ICONS } from '../components/icons/entity-icons';
import { refreshPackageIcons, resetPackageIconsForTests } from './packageIcons';
import {
  BUILT_IN_EXTENSION_KEYS,
  TOOL_GLYPHS,
  isBuiltInExtension,
  parseToolName,
  toolGlyphFor,
  toolGlyphKind,
  type ToolGlyphKind,
  type ToolIcon,
} from './toolGlyph';

const drawn = (Icon: ToolIcon) => {
  const html = render(createElement(Icon, { className: 'mark' })).container.innerHTML;
  cleanup();
  return html;
};

/**
 * Every tool a built-in, platform or in-process extension registers, as
 * enumerated from `crates/` on 2026-10-09, with the glyph it must draw. The
 * point of the table is the row count: a family that silently falls back to
 * the wrench is exactly the defect this module replaced.
 */
const REAL_TOOLS: Record<ToolGlyphKind, string[]> = {
  shell: ['developer__shell', 'developer__shell_status', 'developer__shell_kill'],
  read: ['files__files_read', 'platform__read_session_blob', 'code_execution__read_module'],
  write: ['files__files_write'],
  list: ['files__files_list'],
  search: ['developer__analyze', 'code_execution__search_modules'],
  web: ['webdocuments__web_scrape'],
  image: ['developer__image_processor'],
  document: ['webdocuments__pdf_tool', 'webdocuments__docx_tool'],
  spreadsheet: ['webdocuments__xlsx_tool'],
  archive: ['webdocuments__cache'],
  code: ['code_execution__execute_code', 'compute__compute_python', 'compute__compute_run'],
  knowledge: [
    'knowledge__kb_search',
    'knowledge__kb_read_page',
    'knowledge__kb_write_page',
    'knowledge__kb_list_bases',
    'knowledge__kb_get_active',
    'knowledge__kb_set_active',
    'knowledge__kb_lint',
    'knowledge__kb_merge',
    'knowledge__kb_begin_txn',
    'knowledge__kb_commit_txn',
    'platform__ingest_conversation',
    'platform__ingest_source',
  ],
  crew: ['crew__connections', 'crew__request'],
  workflow: ['platform__manage_workflow'],
  schedule: ['platform__manage_schedule'],
  skill: [
    'skills__searchSkills',
    'skills__loadSkill',
    'skills__searchMarketplaceSkills',
    'skills__installMarketplaceSkill',
    'skills__importSkillPackage',
    'skills__removeSkillPackage',
    'skills__setSkillEnabled',
    'skills__checkSkillUpdates',
    'skills__updateSkills',
  ],
  extension: [
    'extensionmanager__manage_extensions',
    'extensionmanager__search_available_extensions',
    'extensionmanager__install_extension',
    'extensionmanager__browse_marketplace_extensions',
    'extensionmanager__search_marketplace_extensions',
    'extensionmanager__delete_extension_package',
    'extensionmanager__remove_extension',
    'extensionmanager__list_resources',
    'extensionmanager__read_resource',
  ],
  app: [
    'agent_drafter__create_app',
    'agent_drafter__build_app',
    'agent_drafter__list_apps',
    'agent_drafter__preview_app',
    'agent_drafter__export_app',
    'appcontrol__ui_render',
    'appcontrol__ui_ask',
    'evidence__report_evidence',
  ],
  agent: ['workspace__subagent', 'agent_drafter__consult'],
  decision: ['decisions__decide', 'decisions__decision_models'],
  workspace: [
    'workspace__workspace_list',
    'workspace__workspace_read_conversation',
    'workspace__workspace_send_prompt',
    'workspace__workspace_set_tools',
    'workspace__workspace_close',
    'workspace__workspace_watch',
    'workspace__workspace_open',
    'workspace__workspace_read_panel',
    'workspace__workspace_capture_panel',
    'workspace__workspace_show_in_panel',
  ],
  figure: [
    'a2ui__present_surface',
    'a2ui__describe_catalog',
    'a2ui__render_figure',
    'a2ui__describe_figure',
    'a2ui__render_dashboard',
  ],
  copilot: [
    'computercontroller__list_apps',
    'computercontroller__get_app_state',
    'computercontroller__click',
    'computercontroller__perform_secondary_action',
    'computercontroller__scroll',
    'computercontroller__drag',
    'computercontroller__type_text',
    'computercontroller__press_key',
    'computercontroller__set_value',
    'computercontroller__screen_capture',
    'computercontroller__find_elements',
    'computercontroller__wait_for',
    'computercontroller__open_app',
  ],
  // BB-09: every Biorouter Browser tool draws the browser's own glyph, never Copilot's or the web.
  browser: [
    'browser__browser_open',
    'browser__browser_navigate',
    'browser__browser_tabs',
    'browser__browser_snapshot',
    'browser__browser_read',
    'browser__browser_screenshot',
    'browser__browser_scroll',
    'browser__browser_hover',
    'browser__browser_wait',
    'browser__browser_click',
    'browser__browser_fill',
    'browser__browser_type',
    'browser__browser_press',
    'browser__browser_select',
    'browser__browser_dialog',
    'browser__browser_drag',
  ],
  database: ['datasql__data_query', 'datasql__data_sources', 'datasql__data_table'],
  memory: [
    'dictionary__add_terms',
    'dictionary__list_terms',
    'dictionary__remove_added_terms',
    'memory__remember_memory',
    'memory__retrieve_memories',
    'memory__remove_specific_memory',
    'memory__remove_memory_category',
  ],
  plan: [
    'todo__todo_write',
    'todo__todo_add',
    'todo__todo_expand',
    'todo__todo_update',
    'todo__plan_write',
  ],
  recall: ['chatrecall__chatrecall'],
  bug: ['platform__report_bug'],
  done: ['workflow__final_output'],
  unknown: [],
};

describe('toolGlyphKind: every real tool draws its own glyph', () => {
  for (const [kind, names] of Object.entries(REAL_TOOLS)) {
    for (const name of names) {
      it(`${name} -> ${kind}`, () => {
        expect(toolGlyphKind(name)).toBe(kind);
      });
    }
  }
});

describe('the ladder', () => {
  /**
   * ⚠ The defect the full-name match exists for: `toolIconMapping.tsx` keyed on
   * the bare name, so Application Drafter's `list_apps` drew Copilot's Monitor.
   */
  it('keeps two extensions with the same tool name apart', () => {
    expect(toolGlyphKind('agent_drafter__list_apps')).toBe('app');
    expect(toolGlyphKind('computercontroller__list_apps')).toBe('copilot');
  });

  it('reads text_editor by its command', () => {
    expect(toolGlyphKind('developer__text_editor', { command: 'view', path: 'a.rs' })).toBe('read');
    for (const command of ['write', 'str_replace', 'insert', 'undo_edit']) {
      expect(toolGlyphKind('developer__text_editor', { command })).toBe('write');
    }
    // A pending call whose arguments have not streamed yet is an edit, not a read.
    expect(toolGlyphKind('developer__text_editor')).toBe('write');
    expect(toolGlyphKind('developer__text_editor', null)).toBe('write');
    // An older stored message that carries the bare name.
    expect(toolGlyphKind('text_editor', { command: 'view' })).toBe('read');
  });

  it('strips the coding-agent bridge prefix', () => {
    expect(parseToolName('mcp__biorouter__developer__shell')).toEqual({
      extension: 'developer',
      tool: 'shell',
    });
    expect(toolGlyphKind('mcp__biorouter__knowledge__kb_search')).toBe('knowledge');
    expect(parseToolName('exec')).toEqual({ extension: '', tool: 'exec' });
    expect(parseToolName('a__b__c')).toEqual({ extension: 'a', tool: 'b__c' });
  });

  it("draws a coding-agent child's own tools by what they do", () => {
    const child: Record<string, ToolGlyphKind> = {
      Bash: 'shell',
      exec: 'shell',
      exec_command: 'shell',
      Read: 'read',
      Edit: 'write',
      Write: 'write',
      MultiEdit: 'write',
      apply_patch: 'write',
      Grep: 'search',
      Glob: 'list',
      WebFetch: 'web',
      WebSearch: 'web',
      web_search: 'web',
      view_image: 'image',
      Task: 'agent',
      TodoWrite: 'plan',
      update_plan: 'plan',
    };
    for (const [name, kind] of Object.entries(child)) expect(toolGlyphKind(name), name).toBe(kind);
  });

  /**
   * A child tool's name is only trusted bare: an extension that happens to
   * name a tool `Read` keeps its own glyph.
   */
  it('never reads an extension tool by a bare child name', () => {
    expect(toolGlyphKind('acme__Read')).toBe('extension');
  });

  /**
   * V2-18. A chat saved before the Copilot rename names the web, document and
   * cache tools under `computercontroller`; the family row alone would draw a
   * web scrape as desktop control.
   */
  it('draws a legacy computercontroller web or document call by what it did', () => {
    const legacy: Record<string, ToolGlyphKind> = {
      computercontroller__web_scrape: 'web',
      computercontroller__cache: 'archive',
      computercontroller__pdf_tool: 'document',
      computercontroller__docx_tool: 'document',
      computercontroller__xlsx_tool: 'spreadsheet',
      computercontroller__automation_script: 'shell',
    };
    for (const [name, kind] of Object.entries(legacy)) {
      expect(toolGlyphKind(name), name).toBe(kind);
      // The bridge prefix of a coding-agent child changes nothing.
      expect(toolGlyphKind(`mcp__biorouter__${name}`), name).toBe(kind);
      // And each legacy row draws the glyph its `webdocuments` successor draws.
      const successor = name.replace('computercontroller__', 'webdocuments__');
      if (!name.endsWith('automation_script'))
        expect(toolGlyphKind(successor), successor).toBe(kind);
    }
    // The tool that was always desktop control still says so.
    expect(toolGlyphKind('computercontroller__computer_control')).toBe('copilot');
    expect(toolGlyphKind('computercontroller__click')).toBe('copilot');
  });

  /**
   * V2-R5-3. The Developer server used to carry `screen_capture` and a window
   * list; both left it when Biorouter Copilot became the one desktop surface.
   * A chat saved before that names them under `developer`, and the toolbox
   * fallback drew both as code, beside "Ran computer control" with the Copilot
   * glyph.
   */
  it('draws a legacy developer screen capture or window list as desktop control', () => {
    for (const name of ['developer__screen_capture', 'developer__list_windows']) {
      expect(toolGlyphKind(name), name).toBe('copilot');
      expect(toolGlyphKind(`mcp__biorouter__${name}`), name).toBe('copilot');
      expect(toolGlyphFor(name).Icon, name).toBe(TOOL_GLYPHS.copilot);
      // Arguments do not move it: a capture of a window or of a display is one glyph.
      expect(toolGlyphKind(name, { window_title: 'Terminal' }), name).toBe('copilot');
    }
    // The successor draws the same figure, so a new and an old row agree.
    expect(toolGlyphKind('computercontroller__screen_capture')).toBe('copilot');
    // Only those two names moved: the rest of the toolbox keeps its glyphs,
    // and an external extension's same-named tool is still the Puzzle.
    expect(toolGlyphKind('developer__shell')).toBe('shell');
    expect(toolGlyphKind('developer__text_editor', { command: 'view' })).toBe('read');
    expect(toolGlyphKind('developer__brand_new_tool')).toBe('code');
    expect(toolGlyphKind('acme__screen_capture')).toBe('extension');
    expect(toolGlyphKind('screen_capture')).toBe('unknown');
  });

  it('falls back to the extension glyph, then to the wrench', () => {
    expect(toolGlyphKind('acme__do_something')).toBe('extension');
    expect(toolGlyphKind('mcp__github__create_issue')).toBe('extension');
    expect(toolGlyphKind('developer__brand_new_tool')).toBe('code');
    expect(toolGlyphKind('mystery_tool')).toBe('unknown');
    expect(toolGlyphKind('')).toBe('unknown');
    expect(TOOL_GLYPHS.unknown).not.toBe(TOOL_GLYPHS.extension);
  });
});

/**
 * Owner message 11: specific glyphs only for Biorouter's own extensions and
 * tools. A marketplace agent is an external extension like any other, and its
 * tool rows draw one mark whatever its tools are called: the icon its maker
 * shipped, or the Puzzle.
 */
describe('external extensions draw their own icon, or the Puzzle', () => {
  afterEach(() => {
    resetPackageIconsForTests();
    client.setConfig({ headers: { 'X-Secret-Key': null } });
    vi.unstubAllGlobals();
  });

  it('resolves marketplace and invented extensions to the extension glyph', async () => {
    client.setConfig({ headers: { 'X-Secret-Key': 'test' } });
    vi.stubGlobal('fetch', async () => Response.json({ revision: '1', extensions: {} }));
    const puzzle = drawn(ENTITY_ICONS.extension);
    const names = [
      'spokeagent__query_graph',
      'playwrightagent__browser_navigate',
      'ucsfomopagent__run_sql',
      'cdwagent__query',
      'codegraphagent__search',
      'biroffice__docx_edit',
      'acme__read_file',
      'acme__shell',
      'acme__text_editor',
    ];
    const rows = names.map(
      (name) => render(createElement(toolGlyphFor(name).Icon, { className: 'mark' })).container
    );
    await act(async () => refreshPackageIcons());
    names.forEach((name, i) => {
      expect(toolGlyphKind(name, { command: 'view' }), name).toBe('extension');
      expect(rows[i].innerHTML, name).toBe(puzzle);
    });
  });

  /**
   * Nothing is guessed: until the daemon answers, the row keeps a 16px place for the mark, empty.
   * An answer that fails draws the Puzzle, as an extension that ships no icon does.
   */
  it('keeps an empty place of the mark until the daemon answers, and the Puzzle after a failure', async () => {
    client.setConfig({ headers: { 'X-Secret-Key': 'test' } });
    const answers = [
      async () => new Response('', { status: 404 }),
      async () => Response.json({ revision: '1', extensions: {} }),
    ];
    vi.stubGlobal('fetch', () => answers.shift()!());
    const puzzle = drawn(ENTITY_ICONS.extension);
    const { container } = render(
      createElement(toolGlyphFor('acme__query').Icon, { className: 'mark' })
    );
    const place = container.firstElementChild as HTMLElement;
    expect(place).toBeEmptyDOMElement();
    expect(place).toHaveClass('mark');
    expect(place).toHaveStyle({ width: '16px', height: '16px', visibility: 'hidden' });
    await act(async () => new Promise((resolve) => setTimeout(resolve, 5)));
    expect(container.innerHTML).toBe(puzzle);
    await act(async () => refreshPackageIcons());
    await act(async () => new Promise((resolve) => setTimeout(resolve, 5)));
    expect(container.innerHTML).toBe(puzzle);
  });

  describe('once the daemon sends the icons', () => {
    it("draws the maker's on every row of the extension, under any id it has had", async () => {
      const path = 'M2 2L14 14';
      const icon = { color: '#82508e', marks: [{ d: path, stroke: 0 }] };
      client.setConfig({ headers: { 'X-Secret-Key': 'test' } });
      vi.stubGlobal('fetch', async () =>
        Response.json({ revision: '1', extensions: { spoke: icon, developer: icon } })
      );
      const plain = [ENTITY_ICONS.extension, TOOL_GLYPHS.shell].map(drawn);
      const [own, old, ...others] = [
        'spoke__query_graph',
        'spokeagent__query_graph',
        'acme__query_graph',
        'developer__shell',
      ].map(
        (name) => render(createElement(toolGlyphFor(name).Icon, { className: 'mark' })).container
      );
      await act(async () => refreshPackageIcons());
      for (const row of [own, old]) expect(row.querySelector('path')).toHaveAttribute('d', path);
      // The Puzzle for an extension with none. Biorouter's own tools say what the call did.
      expect(others.map((row) => row.innerHTML)).toEqual(plain);
    });
  });

  it('keeps one component for an extension, so a row drawn again keeps its mark', () => {
    const { Icon } = toolGlyphFor('acme__read_file');
    expect(toolGlyphFor('acme__shell').Icon).toBe(Icon);
    // A coding agent's child names the same server through its own MCP prefix.
    expect(toolGlyphFor('mcp__acme__list').Icon).toBe(Icon);
    expect(toolGlyphFor('other__shell').Icon).not.toBe(Icon);
  });

  it("never takes an external extension for one of Biorouter's own", () => {
    for (const name of ['SPOKEAgent', 'spokeagent', 'PlaywrightAgent', 'Some Third Party'])
      expect(isBuiltInExtension(name), name).toBe(false);
  });
});

describe('one glyph per concept', () => {
  /**
   * The family glyphs ARE the entity glyphs. A knowledge tool row, the
   * Knowledge nav row and the composer's knowledge count draw one figure.
   */
  it('takes every component family from ENTITY_ICONS', () => {
    expect(TOOL_GLYPHS.knowledge).toBe(ENTITY_ICONS.knowledge);
    expect(TOOL_GLYPHS.crew).toBe(ENTITY_ICONS.crew);
    expect(TOOL_GLYPHS.workflow).toBe(ENTITY_ICONS.workflow);
    expect(TOOL_GLYPHS.schedule).toBe(ENTITY_ICONS.schedule);
    expect(TOOL_GLYPHS.skill).toBe(ENTITY_ICONS.skill);
    expect(TOOL_GLYPHS.extension).toBe(ENTITY_ICONS.extension);
    expect(TOOL_GLYPHS.app).toBe(ENTITY_ICONS.application);
    expect(TOOL_GLYPHS.agent).toBe(ENTITY_ICONS.agent);
    expect(TOOL_GLYPHS.decision).toBe(ENTITY_ICONS.decision);
  });

  /** `read` and `document` share FileText on purpose (a document tool reads or
   * writes one); every other kind is its own figure. */
  it('gives every other kind a distinct figure', () => {
    const SHARED = new Set<ToolGlyphKind>(['document']);
    const icons = (Object.keys(TOOL_GLYPHS) as ToolGlyphKind[])
      .filter((k) => !SHARED.has(k))
      .map((k) => TOOL_GLYPHS[k]);
    expect(new Set(icons).size).toBe(icons.length);
  });

  /** The acceptance transcript: one distinct glyph per family, and the wrench
   * only for the unknown tool. */
  it('draws ten families with ten different glyphs', () => {
    const calls: Array<[string, Record<string, unknown>?]> = [
      ['developer__shell'],
      ['developer__text_editor', { command: 'view' }],
      ['developer__text_editor', { command: 'str_replace' }],
      ['developer__analyze'],
      ['knowledge__kb_search'],
      ['crew__request'],
      ['todo__todo_write'],
      ['a2ui__present_surface'],
      ['workspace__workspace_list'],
      ['spokeagent__query_graph'],
    ];
    const icons = calls.map(([name, args]) => toolGlyphFor(name, args).Icon);
    expect(new Set(icons).size).toBe(icons.length);
    expect(icons).not.toContain(TOOL_GLYPHS.unknown);
    expect(toolGlyphFor('mystery_tool').Icon).toBe(TOOL_GLYPHS.unknown);
  });

  it('keeps the figure glyph on saved calls without giving it to unrelated extensions', () => {
    for (const key of ['autovisualiser', 'autovisualizer']) {
      for (const tool of ['render_figure', 'describe_figure', 'render_dashboard']) {
        const call = `mcp__biorouter__${key}__${tool}`;
        expect(parseToolName(call)).toEqual({ extension: key, tool });
        expect(toolGlyphFor(call).Icon).toBe(TOOL_GLYPHS.figure);
      }
    }
    expect(toolGlyphKind('external__present_surface')).toBe('extension');
    expect(toolGlyphKind('a2ui_plugin__render_figure')).toBe('extension');
  });

  it('knows a built-in extension by its display name', () => {
    for (const name of [
      'A2UI',
      'Biorouter Copilot',
      'Web & Documents',
      'Auto Visualiser',
      'Application Drafter',
      'Workspace Control',
      'Code Execution',
      'Chat Recall',
      'Extension Manager',
      'decisions',
    ])
      expect(isBuiltInExtension(name), name).toBe(true);
  });
});

/** What the retired `toolIconMapping.tsx` shim answered, now asked of the module itself. */
describe('the answers the old shim gave', () => {
  it('come from the one ladder', () => {
    expect(toolGlyphFor('knowledge__kb_search').Icon).toBe(ENTITY_ICONS.knowledge);
    expect(toolGlyphFor('developer__text_editor', { command: 'view' }).Icon).toBe(TOOL_GLYPHS.read);
    // Its own icon, or the Puzzle: what the rows above draw.
    expect(toolGlyphFor('spokeagent__query_graph').kind).toBe('extension');
    expect(toolGlyphFor('memory__remember_memory').Icon).toBe(TOOL_GLYPHS.memory);
  });
});

// ---------------------------------------------------------------------------
// Drift guards: read the Rust source, the same direction
// `autovis_cdn_desktop_contract.rs` reads the desktop source from Rust.
// ---------------------------------------------------------------------------

const CRATES = join(__dirname, '../../../../crates');
const read = (path: string) => readFileSync(join(CRATES, path), 'utf8');
const nameToKey = (name: string) => name.replace(/\s+/g, '').toLowerCase();

/**
 * `BUILT_IN_EXTENSION_KEYS` is the boundary between "draws its own glyph" and
 * "draws the Puzzle", so it must be exactly the set of keys Biorouter ships.
 * Collected from every place the crates declare one.
 */
describe('BUILT_IN_EXTENSION_KEYS matches the crates', () => {
  function shippedKeys(): Map<string, string> {
    const found = new Map<string, string>(); // key -> where

    // Bundled MCP servers, with the labels the app shows.
    const meta = read('biorouter/src/config/extensions.rs');
    const table = meta.match(/const BUILTIN_EXTENSION_METADATA[\s\S]*?=\s*&\[([\s\S]*?)\];/)?.[1];
    expect(table, 'BUILTIN_EXTENSION_METADATA not found').toBeTruthy();
    for (const m of table!.matchAll(/\(\s*"([^"]+)",\s*"([^"]+)"/g)) {
      found.set(m[1], 'BUILTIN_EXTENSION_METADATA');
    }

    // Platform extensions: a literal name or a module's EXTENSION_NAME.
    const platform = read('biorouter/src/agents/extension.rs');
    for (const m of platform.matchAll(/PlatformExtensionDef\s*\{\s*name:\s*([^,]+),/g)) {
      const expr = m[1].trim();
      let name = expr.match(/^"([^"]+)"$/)?.[1];
      if (!name) {
        const module = expr.match(/(\w+)::EXTENSION_NAME$/)?.[1];
        expect(module, `unreadable platform name ${expr}`).toBeTruthy();
        const src = read(`biorouter/src/agents/${module}.rs`);
        name = src.match(/EXTENSION_NAME:\s*&(?:'static\s+)?str\s*=\s*"([^"]+)"/)?.[1];
      }
      expect(name, `no name for ${expr}`).toBeTruthy();
      found.set(nameToKey(name!), 'PLATFORM_EXTENSIONS');
    }

    // The `platform__*` prefix (not a registered extension).
    const tools = read('biorouter/src/agents/platform_tools.rs');
    const prefix = tools.match(/PLATFORM_EXTENSION_NAME:\s*&str\s*=\s*"([^"]+)"/)?.[1];
    expect(prefix).toBeTruthy();
    found.set(prefix!, 'platform_tools.rs');

    // The workflow's final-output tool prefix.
    const finalOutput = read('biorouter/src/agents/final_output_tool.rs');
    const workflow = finalOutput.match(/FINAL_OUTPUT_TOOL_NAME:\s*&str\s*=\s*"(\w+?)__/)?.[1];
    expect(workflow).toBeTruthy();
    found.set(workflow!, 'final_output_tool.rs');

    // In-process servers an app session injects.
    const apps = read('biorouter-server/src/routes/apps.rs');
    for (const m of apps.matchAll(/add_inprocess_server\(\s*"([^"]+)"/g)) {
      found.set(m[1], 'routes/apps.rs');
    }
    // The servers of an application's own data go through `add_by_level`, by level.
    const byLevel = [...apps.matchAll(/add_by_level\(\s*agent,\s*&manifest\.id,\s*"([^"]+)"/g)].map(
      (m) => m[1]
    );
    expect(byLevel.sort(), 'the scan of add_by_level').toEqual(['compute', 'datasql', 'files']);
    for (const key of byLevel) found.set(key, 'routes/apps.rs');

    // Subprocess servers (`biorouter mcp <name>`).
    const runner = read('biorouter-mcp/src/mcp_server_runner.rs');
    for (const m of runner.matchAll(/"(\w+)"\s*=>\s*Ok\(McpCommand::/g)) {
      found.set(m[1], 'mcp_server_runner.rs');
    }
    return found;
  }

  it('lists every key the crates ship, and nothing else', () => {
    const shipped = shippedKeys();
    // The scan must find a real number of keys, or it proves nothing.
    expect(shipped.size).toBeGreaterThanOrEqual(15);
    for (const [key, where] of shipped) {
      expect(BUILT_IN_EXTENSION_KEYS.has(key), `${key} (${where}) is missing`).toBe(true);
    }
    for (const key of BUILT_IN_EXTENSION_KEYS) {
      expect(shipped.has(key), `${key} is not shipped by any crate`).toBe(true);
    }
  });

  it('finds every bundled extension by the label the app shows', () => {
    const meta = read('biorouter/src/config/extensions.rs');
    const table = meta.match(/const BUILTIN_EXTENSION_METADATA[\s\S]*?=\s*&\[([\s\S]*?)\];/)![1];
    for (const m of table.matchAll(/\(\s*"([^"]+)",\s*"([^"]+)"/g)) {
      expect(isBuiltInExtension(m[1]), m[1]).toBe(true);
      expect(isBuiltInExtension(m[2]), m[2]).toBe(true);
    }
    const display = meta.match(/fn bundled_extension_display_name[\s\S]*?\n\}/)?.[0] ?? '';
    for (const m of display.matchAll(/"([^"]+)"\s*=>\s*return Some\("([^"]+)"\)/g)) {
      expect(isBuiltInExtension(m[2]), m[2]).toBe(true);
    }
  });
});

/**
 * A NEW tool on a built-in server must not ship with the generic Puzzle or the
 * wrench. Reads the servers' `#[tool(...)]` attributes and the platform tool
 * constants, so adding a tool without a glyph fails here.
 */
describe('every built-in server tool has a real glyph', () => {
  const MCP_SRC = join(CRATES, 'biorouter-mcp/src');
  const SERVER_DIRS: Record<string, string> = {
    developer: 'developer',
    knowledge: 'knowledge',
    memory: 'memory',
    webdocuments: 'webdocuments',
    a2ui: 'a2ui',
    autovisualiser: 'a2ui',
    agent_drafter: 'agent_drafter',
    datasql: 'datasql',
    files_server: 'files',
    compute_server: 'compute',
  };
  const TOOL_ATTR =
    /#\[tool\(([\s\S]*?)\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub\s+)?(?:async\s+)?fn\s+(\w+)/g;

  function rustFiles(dir: string): string[] {
    return readdirSync(dir).flatMap((entry) => {
      const path = join(dir, entry);
      if (statSync(path).isDirectory()) return rustFiles(path);
      return entry.endsWith('.rs') && !entry.includes('test') ? [path] : [];
    });
  }

  for (const [dir, extension] of Object.entries(SERVER_DIRS)) {
    it(`${dir}`, () => {
      expect(existsSync(join(MCP_SRC, dir)), `${dir} moved`).toBe(true);
      const names = new Set<string>();
      for (const file of rustFiles(join(MCP_SRC, dir))) {
        for (const m of readFileSync(file, 'utf8').matchAll(TOOL_ATTR)) {
          names.add(m[1].match(/name\s*=\s*"([^"]+)"/)?.[1] ?? m[2]);
        }
      }
      expect(names.size, `no #[tool] found under ${dir}: the scan is vacuous`).toBeGreaterThan(0);
      for (const tool of names) {
        const kind = toolGlyphKind(`${extension}__${tool}`);
        expect(['unknown', 'extension'], `${extension}__${tool}`).not.toContain(kind);
      }
    });
  }

  it('platform tools', () => {
    const src = read('biorouter/src/agents/platform_tools.rs');
    const names = [...src.matchAll(/_TOOL_NAME:\s*&str\s*=\s*"(platform__\w+)"/g)].map((m) => m[1]);
    expect(names.length).toBeGreaterThan(0);
    for (const name of names) {
      expect(['unknown', 'extension'], name).not.toContain(toolGlyphKind(name));
    }
  });

  it('decision tools', () => {
    const src = read('biorouter/src/agents/decisions_extension.rs');
    const names = [...src.matchAll(/_TOOL_NAME:\s*&str\s*=\s*"(decisions__\w+)"/g)].map(
      (m) => m[1]
    );
    expect(names.length).toBeGreaterThan(0);
    for (const name of names) {
      expect(toolGlyphKind(name), name).toBe('decision');
      expect(toolGlyphFor(name).Icon, name).toBe(ENTITY_ICONS.decision);
    }
  });
});
