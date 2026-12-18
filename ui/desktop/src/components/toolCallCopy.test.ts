import { describe, expect, it } from 'vitest';
import catalog from '../../../../crates/biorouter-mcp/src/a2ui/catalog.json';
import {
  FIGURE_NAMES,
  inSentence,
  stepActionPhrase,
  toolActionPhrase,
  toolCallNameWords,
  toolCallPhrase,
  toolDisplayName,
  toolServerName,
  toolNamePhrase,
  toolNameWords,
  toolRowLabel,
} from './toolCallCopy';

describe('toolRowLabel: the verb carries the state', () => {
  it.each([
    ['running', 'Reading package.json'],
    ['done', 'Read package.json'],
    ['failed', 'Failed to read package.json'],
    ['stopped', 'Stopped reading package.json'],
  ] as const)('conjugates a gerund summary while %s', (state, expected) => {
    expect(toolRowLabel('Reading package.json', state)).toBe(expected);
  });

  it('reads a shell row the way Codex does', () => {
    expect(toolRowLabel('Running npm test', 'running')).toBe('Running npm test');
    expect(toolRowLabel('Running npm test', 'done')).toBe('Ran npm test');
    expect(toolRowLabel('Running npm test', 'failed')).toBe('Failed to run npm test');
  });

  it('carries a to-do outcome in the verb (V2-R3-2)', () => {
    expect(toolRowLabel('Completing “Draft #2”', 'done')).toBe('Completed “Draft #2”');
    expect(toolRowLabel('Completing “Draft #2”', 'failed')).toBe('Failed to complete “Draft #2”');
    expect(toolRowLabel('Blocking “Draft #2”', 'done')).toBe('Blocked “Draft #2”');
    expect(toolRowLabel('Blocking “Draft #2”', 'failed')).toBe('Failed to block “Draft #2”');
  });

  it('conjugates delete, which a knowledge base delete needs (V2-R4-3)', () => {
    expect(toolRowLabel('Deleting knowledge base merge-verify', 'running')).toBe(
      'Deleting knowledge base merge-verify'
    );
    expect(toolRowLabel('Deleting knowledge base merge-verify', 'done')).toBe(
      'Deleted knowledge base merge-verify'
    );
    expect(toolRowLabel('Deleting knowledge base merge-verify', 'failed')).toBe(
      'Failed to delete knowledge base merge-verify'
    );
    expect(toolRowLabel('Deleting knowledge base merge-verify', 'stopped')).toBe(
      'Stopped deleting knowledge base merge-verify'
    );
    // The name-built phrase learns it too: a delete operation no longer reads "Running delete row".
    expect(toolActionPhrase(['delete', 'row'])).toBe('Deleting row');
  });

  it('keeps everything after the verb byte for byte', () => {
    expect(toolRowLabel('Marking “Draft #2” complete', 'done')).toBe('Marked “Draft #2” complete');
    expect(toolRowLabel('Delegating: read the logs', 'done')).toBe('Delegated: read the logs');
    expect(toolRowLabel('Searching skills for rna-seq', 'failed')).toBe(
      'Failed to search skills for rna-seq'
    );
  });

  it('never prefixes a verb it cannot conjugate', () => {
    // A plan step's own words, or a tool's display name.
    expect(toolRowLabel('Read the manifest → List the files', 'done')).toBe(
      'Read the manifest → List the files'
    );
    expect(toolRowLabel('Lookup · Id: 7', 'running')).toBe('Lookup · Id: 7');
    expect(toolRowLabel('Lookup · Id: 7', 'failed')).toBe('Failed: Lookup · Id: 7');
    expect(toolRowLabel('Lookup · Id: 7', 'stopped')).toBe('Stopped: Lookup · Id: 7');
  });

  it('does not mistake a capitalized noun for a verb', () => {
    expect(toolRowLabel('Readings from the sensor', 'done')).toBe('Readings from the sensor');
  });
});

describe('figure names', () => {
  it('has words for every kind of figure the app draws', () => {
    const unnamed = catalog.components.Figure.properties.kind.enum.filter(
      (kind) => !FIGURE_NAMES[kind]
    );
    expect(unnamed).toEqual([]);
    expect(FIGURE_NAMES.custom).toBe('custom view');
  });
});

describe('tool names read in sentence case (V2-04)', () => {
  it('splits every identifier style into the same words', () => {
    expect(toolNameWords('installMarketplaceSkill')).toEqual(['install', 'marketplace', 'skill']);
    expect(toolNameWords('agent_drafter/build-app')).toEqual(['agent', 'drafter', 'build', 'app']);
    expect(toolNameWords('files.read')).toEqual(['files', 'read']);
  });

  it('keeps acronyms and product names in capitals and nothing else', () => {
    expect(toolNamePhrase('text_editor')).toBe('text editor');
    expect(toolNamePhrase('ucsf_omop_query')).toBe('UCSF OMOP query');
    expect(toolNamePhrase('agent_drafter_build_app')).toBe('Application Drafter build app');
    expect(toolNamePhrase('autovisualiser_kb_sync')).toBe('Auto Visualiser KB sync');
    expect(toolDisplayName('developer__text_editor')).toBe('Text editor');
  });

  // V2-R2-5: "med cp" was a server's own name split as an identifier.
  it('keeps the spelling of a server name its tools carry as a prefix', () => {
    expect(toolServerName('medcp__MedCP-list_clinical_tables')).toBe('MedCP');
    expect(toolServerName('thirdparty__MedCP-list_clinical_tables')).toBeNull();
    expect(toolServerName('developer__text_editor')).toBeNull();
    expect(toolCallNameWords('medcp__MedCP-list_clinical_tables')).toEqual([
      'medcp',
      'list',
      'clinical',
      'tables',
    ]);
    expect(toolCallPhrase('medcp__MedCP-list_clinical_tables')).toBe('MedCP list clinical tables');
    expect(toolDisplayName('medcp__MedCP-list_clinical_tables')).toBe('MedCP list clinical tables');
    expect(toolCallPhrase('developer__text_editor')).toBe('text editor');
  });

  it('writes a step in its own words mid-sentence, keeping names in capitals', () => {
    expect(inSentence('Read the manifest')).toBe('read the manifest');
    expect(inSentence('list KBs')).toBe('list KBs');
    expect(inSentence('KBs in Soul')).toBe('KBs in Soul');
    expect(inSentence('Application Drafter build app')).toBe('Application Drafter build app');
    expect(inSentence('Biorouter docs')).toBe('Biorouter docs');
  });

  it.each([
    [['ingest', 'conversation'], 'Ingesting conversation'],
    [['cohort', 'lookup'], 'Looking up cohort'],
    [['workspace', 'watch'], 'Watching workspace'],
    [['get', 'page'], 'Getting page'],
    [['authenticate'], 'Authenticating'],
    // A noun that is also a verb only counts as the first word.
    [['smoke', 'test'], 'Running smoke test'],
    [['spreadsheet', 'summary'], 'Running spreadsheet summary'],
    [[], 'Running a tool'],
  ])('names the action of %j', (words, expected) => {
    expect(toolActionPhrase(words)).toBe(expected);
  });

  it('writes only gerunds that conjugate', () => {
    for (const words of [
      ['ingest', 'x'],
      ['cohort', 'lookup'],
      ['set', 'x'],
      ['show', 'x'],
    ]) {
      const phrase = toolActionPhrase(words);
      expect(toolRowLabel(phrase, 'done')).not.toBe(phrase);
      expect(toolRowLabel(phrase, 'failed')).toMatch(/^Failed to [a-z]/);
    }
  });
});

// A Code Execution script's row leads with its first plan step, written by the
// model, usually as an imperative. A verb put in front of that read "Ran run
// ls -la" and "Failed to run write the requested markdown file".
describe('stepActionPhrase: a plan step leads with its own verb', () => {
  it.each([
    ['run ls -la', 'Running ls -la'],
    ['write the requested markdown file', 'Writing the requested markdown file'],
    ['Create the target directory', 'Creating the target directory'],
    ['Read the manifest', 'Reading the manifest'],
    ['lookup the cohort', 'Looking up the cohort'],
    ['  list   KBs ', 'Listing KBs'],
  ])('turns the imperative %j into the gerund the row conjugates', (step, expected) => {
    expect(stepActionPhrase(step)).toBe(expected);
  });

  it('keeps a step that already opens with a gerund', () => {
    expect(stepActionPhrase('running the smoke test')).toBe('Running the smoke test');
    expect(stepActionPhrase('Writing notes')).toBe('Writing notes');
  });

  it.each([
    ['attempt the command', 'Attempt the command'],
    ['active KB', 'Active KB'],
    ['SQL count of samples', 'SQL count of samples'],
    ['READ the docs', 'READ the docs'],
    ['read/write the config', 'Read/write the config'],
    ['constructor of the report', 'Constructor of the report'],
    ['step 1 of 3: Read the signed manifest', 'Step 1 of 3: Read the signed manifest'],
  ])('leaves %j in its own words, in sentence case', (step, expected) => {
    expect(stepActionPhrase(step)).toBe(expected);
  });

  it('never yields a doubled verb in any state', () => {
    for (const step of ['run ls -la', 'write the file', 'create the dir', 'attempt the command']) {
      const summary = stepActionPhrase(step);
      for (const state of ['running', 'done', 'failed', 'stopped'] as const) {
        expect(toolRowLabel(summary, state)).not.toMatch(
          /^(?:Ran|Running|Failed to run|Stopped running) (?:run|write|create|attempt)\b/i
        );
      }
    }
  });
});
