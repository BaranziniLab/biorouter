// The mutant suite for check-crew-manual.mjs. A checker that cannot fail is not
// a gate, so each rule is shown failing on the text it exists to refuse: the
// exact wording the 2026-09-27 Crew audit found (DOCS-1, DOCS-2, DOCS-5, DOCS-6,
// RENDERER-6), or the first fix's wording its review refused, put back into an
// otherwise real tree. The last test is the gate
// itself: the tree as committed passes every rule.
//
// Run: node --test scripts/check-crew-manual.test.mjs
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  checkCrewManual,
  codeSpans,
  landingCrewPage,
  markdownBlocks,
  repoTree,
  rustLiterals,
  rustStrConst,
  saysTemplate,
  tsCopyString,
  tsLiterals,
} from './check-crew-manual.mjs';

const real = repoTree();

/**
 * The real tree with some files rewritten. `edits` maps a path to a function of
 * its current text; a function that returns null deletes the file.
 */
function overlay(edits, base = real) {
  return {
    read(path) {
      const text = base.read(path);
      return path in edits ? edits[path](text) : text;
    },
    list: (dir) => base.list(dir),
  };
}

/** Replace `from` with `to` exactly once, so a mutant never silently misses. */
const swap = (from, to) => (text) => {
  assert.equal(
    text.split(from).length - 1,
    1,
    `expected exactly one occurrence of: ${from.slice(0, 80)}`
  );
  return text.replace(from, to);
};

// The dialog titles are the other half of DOCS-6 (ui/desktop/src/main.ts). Only the Crew
// vault passphrase windows remain, and they already spell the brand right.
const fixed = overlay({});

// The fixed tree is read-only throughout the suite. Mutants, including repeated
// calls on the same overlay, and the final on-disk gate must run independently.
let baseline;
function comparisonFailures(tree) {
  if (tree !== fixed) return checkCrewManual(tree);
  baseline ??= Object.freeze(checkCrewManual(fixed));
  return baseline;
}

const failuresOf = (tree, rule) =>
  comparisonFailures(tree).filter((failure) => failure.startsWith(`${rule}:`));

/** The mutant adds a failure for `rule` that the baseline does not have. */
function assertCaught(edits, rule, pattern) {
  const before = failuresOf(fixed, rule);
  const after = failuresOf(overlay(edits, fixed), rule);
  const added = after.filter((failure) => !before.includes(failure));
  assert.ok(
    added.length > 0,
    `rule ${rule} did not catch the mutant; it reported ${JSON.stringify(after)}`
  );
  if (pattern)
    assert.ok(
      added.some((failure) => pattern.test(failure)),
      `unexpected failures: ${added.join('\n')}`
    );
}

test('only the fixed comparison tree reuses its manual check', (t) => {
  const expected = [...failuresOf(fixed, 'brand')];
  const listing = t.mock.method(fixed, 'list');
  const copy = failuresOf(fixed, 'brand');
  copy.push('brand: a caller changed its result');
  assert.deepEqual(failuresOf(fixed, 'brand'), expected);
  assert.equal(listing.mock.callCount(), 0, 'the fixed tree was scanned again');

  let extra = '\n\nBioRouter mutant marker.\n';
  const changed = overlay({ 'docs/crew/README.md': (text) => text + extra }, fixed);
  assert.ok(failuresOf(changed, 'brand').some((failure) => failure.includes('mutant marker')));
  assert.ok(listing.mock.callCount() > 0, 'the mutant must run the full check');
  extra = '';
  assert.deepEqual(failuresOf(changed, 'brand'), expected);
  assert.deepEqual(failuresOf(fixed, 'brand'), expected);
});

test('markdownBlocks keeps table rows and list items apart and drops fenced code', () => {
  const blocks = markdownBlocks(
    'One\ntwo.\n\n| a | b |\n- item\n```bash\nbiorouter serve\n```\nlast'
  );
  assert.deepEqual(blocks, ['One two.', '| a | b |', '- item', 'last']);
});

test('landingCrewPage reads only the Crew page', () => {
  const html =
    '<div class="doc-page" id="doc-cli">serve</div><div class="doc-page" id="doc-crew">crew</div><div class="doc-page" id="doc-x">x</div>';
  assert.equal(landingCrewPage(html), '<div class="doc-page" id="doc-crew">crew</div>');
});

test('brand: the audited "BioRouter" quote is refused (DOCS-6)', () => {
  assertCaught(
    {
      'docs/crew/privacy-and-security.md': swap(
        '"This computer has no keyring service Biorouter can use…"',
        '"This computer has no keyring service BioRouter can use…"'
      ),
    },
    'brand',
    /privacy-and-security\.md spells the brand/
  );
  assertCaught(
    {
      'docs/crew/README.md': swap('[Crew build campaign]', '[BioRouter Crew build campaign]'),
    },
    'brand'
  );
});

test('brand: an identifier in inline code is not the brand', () => {
  const tree = overlay(
    {
      'docs/crew/administration.md': (text) =>
        `${text}\n\nThe helper is \`BioRouter Computer Use.app\`.\n`,
    },
    fixed
  );
  assert.deepEqual(failuresOf(tree, 'brand'), failuresOf(fixed, 'brand'));
});

test('dialog-titles: the manual and main.ts cannot disagree in either direction (DOCS-6)', () => {
  // The app renames a window and the manual does not follow.
  assertCaught(
    {
      'ui/desktop/src/main.ts': swap(
        "'Confirm Crew vault passphrase'",
        "'Confirm crew vault passphrase'"
      ),
    },
    'dialog-titles',
    /quotes "Confirm Crew vault passphrase", but .* titles it "Confirm crew vault passphrase"/
  );
  // The vault windows, titled through a ternary, are read too.
  assertCaught(
    {
      'docs/crew/privacy-and-security.md': swap(
        '"Initialize Crew encrypted vault"',
        '"Initialize crew encrypted vault"'
      ),
    },
    'dialog-titles',
    /titles it "Initialize Crew encrypted vault"/
  );
});

test('dialog-titles: a main.ts the reader cannot parse fails instead of passing', () => {
  assertCaught(
    { 'ui/desktop/src/main.ts': (text) => text.replaceAll('promptNativeSecret(', 'askForSecret(') },
    'dialog-titles',
    /found no native secret window titles/
  );
});

test('serve: the audited sign-in advice for a serve browser is refused (DOCS-1)', () => {
  assertCaught(
    {
      'docs/crew/getting-started.md': swap(
        'In a terminal, `biorouter crew auth` signs you in instead',
        'In a web browser (`biorouter serve`), sign in from the desktop app or with `biorouter crew auth` instead'
      ),
    },
    'serve',
    /getting-started\.md names biorouter serve without saying Crew does not work there/
  );
});

test('serve: getting-started must state the limit, and the browser guides must list Crew', () => {
  assertCaught(
    {
      'docs/crew/getting-started.md': (text) =>
        text
          .split('\n\n')
          .filter((paragraph) => !paragraph.includes('`biorouter serve`'))
          .join('\n\n'),
    },
    'serve',
    /getting-started\.md must say that Crew does not work/
  );
  assertCaught(
    {
      'docs/deployment/browser-access.md': (text) =>
        text
          .split('\n')
          .filter((l) => !l.startsWith('| Crew |'))
          .join('\n'),
    },
    'serve',
    /browser-access\.md needs a "\| Crew \| \*\*Not available/
  );
  assertCaught(
    {
      'landing/docs.html': (text) =>
        text
          .split('\n')
          .filter((l) => !l.includes('<tr><td>Crew</td>'))
          .join('\n'),
    },
    'serve',
    /What works in a browser" table needs a Crew row/
  );
  assertCaught(
    {
      'README.md': swap(
        'Crew runs in the desktop app and in the `biorouter crew` commands, not in a `biorouter serve` browser.',
        'Crew runs in the desktop app, the `biorouter crew` commands and a `biorouter serve` browser.'
      ),
    },
    'serve',
    /README\.md names Crew and biorouter serve/
  );
});

test('serve: a crew.rs that stops refusing keyless daemons fails the rule instead of passing it', () => {
  assertCaught(
    {
      'crates/biorouter-server/src/routes/crew.rs': (text) =>
        text.replaceAll('NoKeyInstalled', 'NoKeyAvailable'),
    },
    'serve',
    /no longer maps NoKeyInstalled/
  );
});

test('host-reach: the audited "or the host" rows are refused (DOCS-2)', () => {
  assertCaught(
    {
      'docs/crew/teams-channels-and-people.md': swap(
        '| Add people to a team | The team owner, or the host if the host is in the team |',
        '| Add people to a team | The team owner or the host |'
      ),
    },
    'host-reach',
    /Add people to a team/
  );
  assertCaught(
    {
      'docs/crew/teams-channels-and-people.md': swap(
        '| Add people to a channel | The channel owner, or the host if the host is in the channel |',
        '| Add people to a channel | The channel owner, or the host through the team |'
      ),
    },
    'host-reach',
    /Add people to a channel/
  );
  assertCaught(
    {
      'landing/docs.html': swap(
        "<tr><td>Add people</td><td>The team's creator or the channel owner, and the host in a team or channel the host is in</td>",
        "<tr><td>Add people</td><td>The team's creator or the channel owner, and the host</td>"
      ),
    },
    'host-reach',
    /landing\/docs\.html#crew lets the host add people/
  );
});

test('readme: the front page names Crew while the sidebar has it (DOCS-5)', () => {
  assertCaught(
    {
      'README.md': (text) =>
        text
          .split('\n')
          .filter((l) => !l.startsWith('| **Work with your lab** |'))
          .join('\n'),
    },
    'readme',
    /no row for Crew/
  );
  assertCaught(
    { 'README.md': (text) => text.replaceAll('](docs/crew/README.md)', '](docs/README.md)') },
    'readme',
    /does not link the Crew user manual/
  );
});

test('spec: the redesign spec may not deny what shipped (RENDERER-6)', () => {
  const spec = 'docs/crew/design/ui-redesign-spec.md';
  const statusLine = (text) => text.split('\n').find((line) => line.startsWith('> **Status:**'));
  assertCaught(
    {
      [spec]: (text) =>
        text.replace(
          statusLine(text),
          '> **Status:** Current. Approved design, 2026-09-23. Nothing in it is built yet; the implementation workplan builds it in packages.'
        ),
    },
    'spec',
    /says nothing in it is built/
  );
  assertCaught(
    {
      [spec]: (text) =>
        text.replace(
          /\| Attach \| .*\|/,
          "| Attach | Ghost round `Paperclip`. No drag-and-drop: Crew's file capability comes only from the main-process picker. |"
        ),
    },
    'spec',
    /no drag and drop/
  );
  assertCaught(
    {
      [spec]: (text) =>
        text.replace(
          /\| \*\*Body\*\* \| .*\|/,
          '| **Body** | `text-body whitespace-pre-wrap [overflow-wrap:anywhere]`, plain text as today; long bodies fold with `utils/messageClamp.ts`. |'
        ),
    },
    'spec',
    /plain text/
  );
  assertCaught(
    {
      [spec]: (text) =>
        text.replace(
          /\| `file\.\*` \| .*\|/,
          '| `file.*` | **Save attachment** (tooltip Save {name}) · **Preview image** · Attachment · Copy file ID · Copy SHA-256 |'
        ),
    },
    'spec',
    /Save attachment/
  );
});

test('rustStrConst reads a Rust string constant as rustc would', () => {
  const source =
    'pub const OTHER: &str = "no";\n' +
    'pub const SENTENCE: &str = "Crew isn\'t \\\n    here. Say \\"why\\".";\n';
  assert.equal(rustStrConst(source, 'SENTENCE'), 'Crew isn\'t here. Say "why".');
  assert.equal(rustStrConst(source, 'MISSING'), null);
});

// The page a `biorouter serve` browser shows in place of Crew (CROSSCUT-5), and
// the sentence its daemon refuses a Crew request with.
const TROUBLE = 'docs/crew/connections-and-troubleshooting.md';
const CREW_APP = 'ui/desktop/src/components/crew/CrewApp.tsx';
const NEEDS_DESKTOP = 'ui/desktop/src/components/crew/CrewNeedsDesktop.tsx';
const AUTHENTICATION = 'crates/biorouter-server/src/routes/crew_authentication.rs';
const ROUND_ONE_BROWSER_ACCESS =
  '| Crew | **Not available.** Every Crew action, even listing saved workspaces, needs proof that a person is at this computer, and the daemon `biorouter serve` starts never holds it. The Crew routes refuse it with `crew_human_authority_unavailable`, and no setting in the browser changes that. Use Crew in the desktop application, or with `biorouter crew` in a terminal. See the [Crew user manual](../crew/README.md). |';

test('needs-desktop: the first fix, which named no page a serve browser shows, is refused (DOCS-1)', () => {
  assertCaught(
    {
      'docs/crew/getting-started.md': (text) =>
        text
          .split('\n')
          .map((line) =>
            line.startsWith('Crew works only in the desktop app')
              ? 'Crew works only in the desktop app and with `biorouter crew`. It does not work in a web browser opened with `biorouter serve`: the background service that `biorouter serve` starts cannot confirm that a person is acting, so it refuses every Crew action, even listing your workspaces. Signing in again or restarting does not change that.'
              : line
          )
          .join('\n'),
    },
    'needs-desktop',
    /getting-started\.md does not quote the page a serve browser shows, "Crew needs the Biorouter desktop app"/
  );
  assertCaught(
    {
      'docs/crew/README.md': swap(
        ': it shows "Crew needs the Biorouter desktop app" there, for the reason',
        ', for the reason'
      ),
    },
    'needs-desktop',
    /docs\/crew\/README\.md does not quote the page/
  );
  assertCaught(
    {
      'docs/deployment/browser-access.md': (text) =>
        text
          .split('\n')
          .map((line) => (line.startsWith('| Crew |') ? ROUND_ONE_BROWSER_ACCESS : line))
          .join('\n'),
    },
    'needs-desktop',
    /browser-access\.md's Crew row must open "\*\*Not available, and it says so before you try\.\*\*"/
  );
  assertCaught(
    {
      'landing/docs.html': (text) =>
        text.replace(
          /<tr><td>Crew<\/td><td>No\b[^\n]*<\/td><\/tr>/,
          '<tr><td>Crew</td><td>No. Every Crew action needs proof that a person is at this computer, and the daemon <code>serve</code> starts never holds it. Use Crew in the desktop app or with <code>biorouter crew</code> in a terminal.</td></tr>'
        ),
    },
    'needs-desktop',
    /"What works in a browser" Crew row does not quote "Crew needs the Biorouter desktop app"/
  );
  assertCaught(
    {
      [TROUBLE]: (text) =>
        text
          .split('\n')
          .filter((line) => !line.startsWith('| "Crew needs the Biorouter desktop app"'))
          .join('\n'),
    },
    'needs-desktop',
    /has no message row for "Crew needs the Biorouter desktop app"/
  );
});

test('needs-desktop: the manual may not send a serve browser to a message it never shows (DOCS-1)', () => {
  // The sign-in row: CrewAuthentication never mounts in a serve browser any more.
  assertCaught(
    {
      [TROUBLE]: swap(
        '| "The local daemon is not available." or "Invalid daemon authentication session." | Quit and reopen Biorouter. |\n',
        '| "The local daemon is not available." or "Invalid daemon authentication session." | Quit and reopen Biorouter. |\n' +
          '| "Signing in needs the Biorouter desktop app." | You are in a web browser, where Crew does not work ([Getting started](getting-started.md)). Use the desktop app, or run `biorouter crew auth` in a terminal. |\n'
      ),
    },
    'needs-desktop',
    /tells a serve browser reader about "Signing in needs the Biorouter desktop app\."/
  );
  // The keyless refusal's row, led by browser advice for a message the browser no longer shows.
  assertCaught(
    {
      [TROUBLE]: swap(
        '| "This daemon cannot verify human Crew actions…" | See [Replace an old background service](#replace-an-old-background-service). |',
        '| "This daemon cannot verify human Crew actions…" | In a web browser opened with `biorouter serve`, Crew never works, and nothing you do there changes that. Use the desktop app, or `biorouter crew` in a terminal. In the desktop app, see [Replace an old background service](#replace-an-old-background-service). |'
      ),
    },
    'needs-desktop',
    /tells a serve browser reader about "This daemon cannot verify human Crew actions…"/
  );
  // The restart section's note that the refusal "also appears in every web browser".
  assertCaught(
    {
      [TROUBLE]: swap(
        '- "This daemon cannot verify human Crew actions…"\n\nTo replace',
        '- "This daemon cannot verify human Crew actions…"\n\n' +
          'The last one also appears in every web browser opened with `biorouter serve`. That service cannot confirm that a person is acting, so Crew never works there, and the steps below do not help. Use the desktop app or `biorouter crew` instead.\n\nTo replace'
      ),
    },
    'needs-desktop',
    /"Replace an old background service" sends a browser reader to a restart/
  );
});

test('needs-desktop: the page title and the manual cannot drift in either direction', () => {
  // The page is renamed and the manual does not follow: its old quotes are refused too.
  assertCaught(
    {
      [NEEDS_DESKTOP]: swap(
        "title: 'Crew needs the Biorouter desktop app'",
        "title: 'Crew needs the desktop app'"
      ),
    },
    'needs-desktop',
    /quotes "Crew needs the Biorouter desktop app", but .* titles the page "Crew needs the desktop app"/
  );
  // A reader that cannot find the title fails instead of passing.
  assertCaught(
    { [NEEDS_DESKTOP]: swap("title: 'Crew needs", "heading: 'Crew needs") },
    'needs-desktop',
    /found no crewNeedsDesktopCopy\.title/
  );
  // Keeping the copy constant while displaying another title must fail too.
  assertCaught(
    { [NEEDS_DESKTOP]: swap('title={crewNeedsDesktopCopy.title}', 'title="Please sign in"') },
    'needs-desktop',
    /no longer shows crewNeedsDesktopCopy\.title/
  );
});

test('needs-desktop: the served route must open the page before mounting desktop Crew', () => {
  const branch =
    'if (isBrowserSurface())\n    return <CrewNeedsDesktop action={<CapabilityDefault capability="crew" />} />;';
  for (const replacement of [
    '',
    '/* ' + branch + ' */',
    branch.replace('isBrowserSurface()', '!isBrowserSurface()'),
    branch.replace('<CapabilityDefault capability="crew" />', '<CrewDesktopApp />'),
    'useCrewController(CREW_APP_OPTIONS);\n  ' + branch,
  ]) {
    assertCaught(
      { [CREW_APP]: swap(branch, replacement) },
      'needs-desktop',
      /no longer returns CrewNeedsDesktop .* on the browser surface/
    );
  }
});

test("needs-desktop: the daemon's serve sentence is quoted as it begins, and only while it exists", () => {
  const refusal = rustStrConst(real.read(AUTHENTICATION) || '', 'CREW_NEEDS_THE_DESKTOP');
  assert.ok(refusal, `${AUTHENTICATION} defines CREW_NEEDS_THE_DESKTOP`);
  // The daemon rewords its sentence and the manual keeps the old words.
  assertCaught(
    {
      [AUTHENTICATION]: swap(
        '"Crew isn\'t available in a browser opened with \\',
        '"Crew is not available in a browser that \\'
      ),
    },
    'needs-desktop',
    /quotes "Crew isn't available in a browser opened with biorouter serve…", which is not how/
  );
  // The constant is gone: a manual that still quotes it describes a refusal nobody gives.
  assertCaught(
    {
      [AUTHENTICATION]: (text) =>
        text.replaceAll('CREW_NEEDS_THE_DESKTOP', 'SERVE_BROWSER_REFUSAL'),
    },
    'needs-desktop',
    /defines no CREW_NEEDS_THE_DESKTOP/
  );
  // The manual misquotes it.
  assertCaught(
    {
      [TROUBLE]: swap(
        '"Crew isn\'t available in a browser opened with biorouter serve…"',
        '"Crew isn\'t available in the browser…"'
      ),
    },
    'needs-desktop',
    /quotes "Crew isn't available in the browser…", which is not how/
  );
});

// ── The wave-2 rules (W2-DOC-3, -4, -6, -7, -8). Each mutant puts back the
// manual's text from before the 2026-09-28 update, or rewords the code it
// quotes, and the rule must notice.
const COMMAND_LINE = 'docs/crew/command-line.md';
const AGENTS = 'docs/crew/agents-and-chat-access.md';
const MESSAGES = 'docs/crew/messages-and-files.md';
const PRIVACY = 'docs/crew/privacy-and-security.md';
const LANDING = 'landing/docs.html';
const CLI_OUTPUT_RS = 'crates/biorouter-cli/src/commands/crew/output.rs';

test('codeSpans reads single and double backtick spans', () => {
  assert.deepEqual(codeSpans('Run `auth`, then ``It said `x` twice.`` and `y`.'), [
    'auth',
    'It said `x` twice.',
    'y',
  ]);
});

test('saysTemplate: all of a sentence, its first sentences, or its opening words', () => {
  const template =
    "Crew couldn't confirm whether this reached {workspace}. Check the channel, then retry.";
  assert.ok(
    saysTemplate(
      "Crew couldn't confirm whether this reached lab. Check the channel, then retry.",
      template
    )
  );
  assert.ok(saysTemplate('Crew couldn’t confirm whether this reached lab.', template));
  assert.ok(saysTemplate('Crew couldn’t confirm whether this reached {workspace}…', template));
  assert.ok(saysTemplate("Crew couldn't confirm whether", template));
  assert.ok(!saysTemplate("Crew couldn't confirm whether this arrived at lab.", template));
  assert.ok(!saysTemplate("Crew couldn't confirm whether this reached lab. Try again.", template));
  assert.ok(!saysTemplate("Crew couldn't confirm that…", template));
});

test("daemon-sentences: a quote of the daemon's sentence is that sentence, and the pages that need it quote it", () => {
  // The manual rewords a sentence the daemon writes.
  assertCaught(
    {
      [AGENTS]: swap(
        '"This chat\'s model is fixed by its Crew access. Start a new chat to use another model."',
        '"This chat\'s model is fixed. Start a new chat."'
      ),
    },
    'daemon-sentences',
    /quotes "This chat's model is fixed\. Start a new chat\.", which is not how MODEL_FIXED_TEXT/
  );
  // The daemon rewords it and the manual keeps the old words.
  assertCaught(
    {
      'crates/biorouter/src/crew/refusal.rs': swap(
        '"This chat\'s model is fixed by its Crew access. Start a new chat to use another model."',
        '"This chat\'s model is fixed by its Crew grant. Start a new chat to use another model."'
      ),
    },
    'daemon-sentences',
    /which is not how MODEL_FIXED_TEXT/
  );
  // The command-line page loses its quote of the missing-keyring refusal (SETUPHPC-F1).
  assertCaught(
    {
      [COMMAND_LINE]: swap(
        '``This computer has no keyring service Biorouter can use. Run `biorouter crew credentials init` to keep Crew keys in an encrypted vault, then try again.``',
        'an opaque refusal'
      ),
    },
    'daemon-sentences',
    /command-line\.md does not quote CREDENTIAL_STORE_UNAVAILABLE_TEXT/
  );
  // The retry section without the crew_outcome_unknown sentence (R-3).
  assertCaught(
    {
      [COMMAND_LINE]: swap(
        "such as `Crew couldn't confirm whether this reached lab. Check the channel, then retry with the same request ID.`, ",
        ''
      ),
    },
    'daemon-sentences',
    /does not quote the crew_outcome_unknown sentence/
  );
  // A storage sentence the broker never wrote.
  assertCaught(
    {
      [COMMAND_LINE]: swap(
        'A sentence that starts `The workspace server is out of disk space`',
        'A sentence that starts `The workspace server is out of room, please restart.`'
      ),
    },
    'daemon-sentences',
    /quotes "The workspace server is out of room, please restart\.", which is not how the storage_full/
  );
  // A reader whose constant is gone fails instead of passing.
  assertCaught(
    {
      'crates/biorouter/src/crew/refusal.rs': (text) =>
        text.replaceAll('MODEL_FIXED_TEXT', 'CHAT_MODEL_SENTENCE'),
    },
    'daemon-sentences',
    /found no MODEL_FIXED_TEXT/
  );
});

test('refusal-codes and ssh-codes: every code the daemon and the command line give is in the command-line page', () => {
  // The manual as it was: no word of an uncertain outcome's code.
  assertCaught(
    {
      [COMMAND_LINE]: (text) =>
        text.replaceAll('`crew_outcome_unknown`', 'the uncertain-outcome code'),
    },
    'refusal-codes',
    /never names the daemon's refusal code `crew_outcome_unknown`/
  );
  // A new refusal code the page does not know.
  assertCaught(
    {
      'crates/biorouter/src/crew/refusal.rs': (text) =>
        `${text}\npub const SOMETHING_NEW: &str = "crew_something_new";\n`,
    },
    'refusal-codes',
    /`crew_something_new`/
  );
  // The SSH table as it was, without the key-refused and stopped-server rows (W2-DMN-5).
  assertCaught(
    {
      [COMMAND_LINE]: (text) =>
        text
          .split('\n')
          .filter((line) => !/^\| `crew_(ssh_key_refused|broker_not_running)` \|/.test(line))
          .join('\n'),
    },
    'ssh-codes',
    /no row for `crew_ssh_key_refused`/
  );
});

test('notifications: the manual may not deny what the desktop app does (M2)', () => {
  assertCaught(
    {
      [MESSAGES]: swap(
        'A channel with unread messages shows its name in bold, with a count, in the Crew sidebar. The',
        'Crew sends no system notifications or sounds. A channel with unread messages shows its name in bold, with a count, in the Crew sidebar. The'
      ),
    },
    'notifications',
    /messages-and-files\.md says Crew does not notify/
  );
  assertCaught(
    {
      [LANDING]: swap(
        '<li>Typing <code>@bob</code> mentions Bob.',
        '<li>Typing <code>@bob</code> does not notify Bob.'
      ),
    },
    'notifications',
    /landing\/docs\.html#crew says Crew does not notify/
  );
  assertCaught(
    { [MESSAGES]: (text) => text.replaceAll('mentioned you in #general', 'wrote in #general') },
    'notifications',
    /does not quote a "… mentioned you in #channel" notification/
  );
});

test('pause-reasons: every reason a paused transfer shows is listed (FILES-F4)', () => {
  assertCaught(
    { [MESSAGES]: (text) => text.replaceAll('"The connection dropped"', 'a dropped connection') },
    'pause-reasons',
    /does not list the pause reason "The connection dropped"/
  );
  assertCaught(
    {
      'ui/desktop/src/components/crew/state/crewStatus.ts': swap(
        "[/^Transfer stopped\\b/, 'It stopped'],",
        "[/^Transfer stopped\\b/, 'It stopped'],\n  [/^Disk full\\b/, 'The disk is full'],"
      ),
    },
    'pause-reasons',
    /does not list the pause reason "The disk is full"/
  );
});

test('cancel-upload: an unfinished upload can be cancelled, so the manual may not say it cannot (FILES-F7)', () => {
  assertCaught(
    {
      [MESSAGES]: swap(
        '- Crew cannot delete a finished upload, even one you remove from your message.',
        '- Crew cannot delete an upload, even one you remove from your message.'
      ),
    },
    'cancel-upload',
    /says an upload cannot be deleted/
  );
  assertCaught(
    { [MESSAGES]: (text) => text.replaceAll('**Cancel upload**', 'the ×') },
    'cancel-upload',
    /does not name \*\*Cancel upload\*\*/
  );
});

test('privacy-confirm: going public from a terminal asks for the name (CLI-10)', () => {
  assertCaught(
    {
      [PRIVACY]: swap(
        'To change it from a terminal, see [Privacy settings](command-line.md#privacy-settings). Going public there asks you to type the workspace name, as the desktop does; in a script, add `--confirm WORKSPACE`.',
        'To change it from a terminal, see [Privacy settings](command-line.md#privacy-settings), where the commands ask for no typed confirmation.'
      ),
    },
    'privacy-confirm',
    /privacy-and-security\.md says the privacy commands need no typed confirmation/
  );
  assertCaught(
    {
      [LANDING]: swap(
        'ask you to type the workspace name first, as the desktop app does. In a script, add <code>--confirm WORKSPACE</code>.',
        'take effect at once, with no typed confirmation.'
      ),
    },
    'privacy-confirm',
    /landing\/docs\.html#crew says the privacy commands need no typed confirmation/
  );
});

test('share-dialog: the manual quotes the Share message, never the title macOS hides (DW-15)', () => {
  assertCaught(
    {
      [LANDING]: swap(
        `Crew asks, for example, 'Share "counts.csv" (55 KB) to Crew?'. Check the full path it shows, and choose`,
        'check the full path in the "Share file to Crew" window and choose'
      ),
    },
    'share-dialog',
    /names the Share window "Share file to Crew"/
  );
});

test('settings-title: the settings dialog is named by its title (DW-18)', () => {
  assertCaught(
    {
      [AGENTS]: swap(
        '- The **Agent access** tab of "{workspace} settings": workspace menu > **Agent access…**.',
        '- **Agent access** in Workspace settings: workspace menu > **Agent access…**.'
      ),
    },
    'settings-title',
    /agents-and-chat-access\.md names a "Workspace settings" dialog/
  );
});

test('product-docs: the landing and product pages match the provider screens and key storage (W2-DOC-8)', () => {
  // The audited key storage promise, back in the secret-storage page.
  assertCaught(
    {
      'docs/security/secret-storage.md': swap(
        'While the credential store answers, secrets never\ntouch disk in plaintext,',
        'Secrets never touch disk in plaintext,'
      ),
    },
    'product-docs',
    /secret-storage\.md promises keys never reach a plaintext file/
  );
  // A Launch button on every card.
  assertCaught(
    {
      'docs/getting-started/installation.md': swap(
        '**Desktop:** to change the model of a chat,',
        '**Desktop:** Models > Chat models > select a provider card > Configure or Launch. To change the model of a chat,'
      ),
    },
    'product-docs',
    /installation\.md promises a Launch button/
  );
  // The "Commercial" group, in a provider page and in the landing page.
  assertCaught(
    {
      'docs/providers/zai-glm.md': swap(
        'Appears in the one provider list, which has no group headings,',
        'Appears in the provider list under Commercial,'
      ),
    },
    'product-docs',
    /zai-glm\.md names a "Commercial" group/
  );
  // The old mode names in a table row, whose cells a reader must keep apart.
  assertCaught(
    {
      [LANDING]: swap(
        '<tr><td>Manual</td><td><code>approve</code></td>',
        '<tr><td>Manual Approval</td><td><code>approve</code></td>'
      ),
    },
    'product-docs',
    /names a permission mode as the app does not/
  );
  // The SageMaker row without its default.
  assertCaught(
    {
      [LANDING]: swap(
        '<td><strong>AWS SageMaker TGI</strong></td><td><code>sagemaker-tgi-endpoint</code></td>',
        '<td><strong>AWS SageMaker TGI</strong></td><td>none</td>'
      ),
    },
    'product-docs',
    /SageMaker TGI row does not name its default model sagemaker-tgi-endpoint/
  );
  // The provider screens stop showing Use on the first run screen only: the rule says so, for the
  // condition going and for the button being another one.
  const cardButtons =
    'ui/desktop/src/components/settings/providers/subcomponents/buttons/DefaultCardButtons.tsx';
  assertCaught(
    {
      [cardButtons]: swap(
        'provider.is_configured && isOnboardingPage) {',
        'provider.is_configured) {'
      ),
    },
    'product-docs',
    /no longer shows Use on the first run screen only/
  );
  assertCaught(
    {
      [cardButtons]: swap('<UseProviderButton', '<ConfigureSettingsButton'),
    },
    'product-docs',
    /no longer shows Use on the first run screen only/
  );
});

test('tsCopyString reads a nested copy string and says when the path is gone', () => {
  const source = [
    'export const copy = {',
    "  newer: 'Newer messages',",
    '  removeMember: {',
    '    title: (who: string) => `Remove ${who}?`,',
    '    description:',
    "      'They’ll lose access. It\\'s kept.',",
    '  },',
    '};',
  ].join('\n');
  assert.equal(tsCopyString(source, 'newer'), 'Newer messages');
  assert.equal(tsCopyString(source, 'removeMember.description'), "They’ll lose access. It's kept.");
  assert.equal(tsCopyString(source, 'removeMember.confirm'), null);
  assert.equal(tsCopyString(source, 'missing.description'), null);
});

// The Crew design documents as they stood before the wave-2 amendments
// (W2-STR-1): each mutant puts one pre-amendment row back into the real tree.
const SPEC_DOC = 'docs/crew/design/ui-redesign-spec.md';
const PROTOCOL_DOC = 'docs/crew/design/protocol-contract.md';
const NAMING_DOC = 'docs/crew/design/naming-design.md';
const CLI_GUIDE_DOC = 'docs/crew/design/cli-guide.md';

test('design: the UI spec has a row for every connect failure the desktop words (W2-STR-1, F5, R-7)', () => {
  const dropRow = (code) => (text) =>
    text
      .split('\n')
      .filter((line) => !line.startsWith(`| \`${code}\` |`))
      .join('\n');
  assertCaught({ [SPEC_DOC]: dropRow('crew_ssh_key_refused') }, 'design', /crew_ssh_key_refused/);
  assertCaught(
    { [SPEC_DOC]: dropRow('crew_broker_not_running') },
    'design',
    /crew_broker_not_running/
  );
  // The other direction: a code the desktop learns later needs a row too.
  assertCaught(
    {
      'ui/desktop/src/components/crew/state/connectFailure.ts': swap(
        "  crew_ssh_failed: 'ssh_failed',",
        "  crew_ssh_failed: 'ssh_failed',\n  crew_ssh_banner_refused: 'ssh_failed',"
      ),
    },
    'design',
    /crew_ssh_banner_refused/
  );
  // A reader that finds nothing fails rather than passing.
  assertCaught(
    {
      'ui/desktop/src/components/crew/state/connectFailure.ts': (text) =>
        text.replaceAll('CONNECT_FAILURE_CODES', 'CONNECT_CODES'),
    },
    'design',
    /update this reader/
  );
});

test('design: the protocol contract names what the broker sends (W2-STR-1, M1, M18, R-2, R-3)', () => {
  assertCaught(
    { [PROTOCOL_DOC]: (text) => text.replaceAll('`presence_v1`', 'presence') },
    'design',
    /capability `presence_v1`/
  );
  assertCaught(
    { [PROTOCOL_DOC]: (text) => text.replaceAll('`online_principal_ids`', 'who is online') },
    'design',
    /field `online_principal_ids`/
  );
  assertCaught(
    { [PROTOCOL_DOC]: (text) => text.replaceAll('`usage', '`the usage report') },
    'design',
    /field `usage`/
  );
  assertCaught(
    { [PROTOCOL_DOC]: (text) => text.replaceAll('`not_delivered`', 'a refusal') },
    'design',
    /refusal code `not_delivered`/
  );
  // A capability the broker advertises later is caught from the code's side.
  assertCaught(
    {
      'crates/biorouter-crew/src/broker.rs': swap(
        '            "presence_v1",\n',
        '            "presence_v1",\n            "typing_v1",\n'
      ),
    },
    'design',
    /capability `typing_v1`/
  );
});

test('design: the UI spec quotes the wave-2 strings it pins (W2-STR-1, M6, M7, AG-F1, M11)', () => {
  assertCaught(
    { [SPEC_DOC]: (text) => text.replaceAll('Jump to first unread', 'Jump to the unread') },
    'design',
    /jumpToFirstUnread/
  );
  assertCaught(
    {
      [SPEC_DOC]: (text) =>
        text.replaceAll(
          "The first access fixes this chat's workspace, channel and model.",
          'Access ends when you revoke it.'
        ),
    },
    'design',
    /fixedOnFirstAccess/
  );
  assertCaught(
    {
      [SPEC_DOC]: (text) =>
        text.replaceAll('You can add them again with Add people.', 'You can invite them again.'),
    },
    'design',
    /removeChannelMember\.description/
  );
  assertCaught(
    {
      'ui/desktop/src/components/crew/timeline/copy.ts': (text) =>
        text.replace('jumpToFirstUnread:', 'jumpToUnread:'),
    },
    'design',
    /has no string jumpToFirstUnread/
  );
});

test('design: the naming design and the CLI guide may not deny what shipped (W2-STR-1, DW-10, R-3)', () => {
  const statusLine = (text) => text.split('\n').find((line) => line.startsWith('> **Status:**'));
  assertCaught(
    {
      [NAMING_DOC]: (text) =>
        text.replace(
          statusLine(text),
          '> **Status:** Current. Approved design, 2026-09-23. Nothing in it is built yet; [implementation status](implementation-status.md) records progress.'
        ),
    },
    'design',
    /says nothing in it is built/
  );
  assertCaught(
    { [CLI_GUIDE_DOC]: (text) => text.replaceAll('`crew_outcome_unknown`', 'an unknown outcome') },
    'design',
    /crew_outcome_unknown/
  );
});

// ── The third round (T3-DOC-*). Each mutant puts back the manual's text as the
// 2026-09-28 live check found it, or rewords the code it quotes.
const HOSTING = 'docs/crew/hosting-a-workspace.md';
const SHARE_PATH = 'ui/desktop/src/utils/crewSharePath.ts';
const DIALOGS_COPY = 'ui/desktop/src/components/crew/dialogs/copy.ts';

test('markdownBlocks keeps a list item whole over its wrapped lines', () => {
  assert.deepEqual(markdownBlocks('- After "one\n  two", three.\n- next\n\npara'), [
    '- After "one two", three.',
    '- next',
    'para',
  ]);
});

test('rustLiterals and tsLiterals read the strings the code shows, not its comments or tests', () => {
  const rust = [
    '/// "Added in a comment"',
    'fn f() { format!("Added {person} to {}. \\',
    '    They can now see {}.", a, b); }',
    '#[cfg(test)]',
    'mod tests {',
    '    const X: &str = "Added in a test";',
    '}',
  ].join('\n');
  assert.deepEqual(rustLiterals(rust), ['Added {person} to {}. They can now see {}.']);
  const ts = [
    '/** "Identity file must be an absolute path" */',
    "// 'a comment'",
    'export const copy = {',
    "  plain: 'It’s \\'plain\\'.',",
    '  held: (who: string) => `Added ${who} to ${team}.`,',
    '};',
  ].join('\n');
  assert.deepEqual(tsLiterals(ts), ["It’s 'plain'.", 'Added {who} to {team}.']);
});

test('app-sentences: the manual quotes the members add line, the share note and the Identity file note as they are shown (T3-DOC-1)', () => {
  // The three quotes as the live check found them.
  assertCaught(
    {
      [HOSTING]: swap(
        'It prints a line such as `Added "Bob Lee" (@bob) to #methods.`',
        'It prints "Added. @bob can now see #methods."'
      ),
    },
    'app-sentences',
    /hosting-a-workspace\.md quotes "Added\. @bob can now see #methods\.", which is not how the "Added …" summaries/
  );
  assertCaught(
    {
      [MESSAGES]: (text) =>
        text.replace(
          /- After "Your connection is now Private;[\s\S]*?note that asks you to refresh the workspace\./,
          '- After "Connection privacy changed" or a note that asks you to refresh the workspace, wait until\n  the status row reads "Connected", then drop or choose the file again.'
        ),
    },
    'app-sentences',
    /messages-and-files\.md quotes "Connection privacy changed", which is not how the crew_mode_mismatch share notes/
  );
  assertCaught(
    {
      [TROUBLE]: (text) =>
        text.replace(
          /^\| "Use the key file’s full path…".*$/m,
          '| "Identity file must be an absolute path" | Enter a path that starts with `/`, or leave the field empty. |'
        ),
    },
    'app-sentences',
    /connections-and-troubleshooting\.md does not quote the Identity file note/
  );
  // The code rewords a note and the manual keeps the old words.
  assertCaught(
    {
      [SHARE_PATH]: swap(
        'this file was checked for ${modeName(expected)}. Refresh Crew and',
        'this file was checked for ${modeName(expected)}. Reload Crew and'
      ),
    },
    'app-sentences',
    /quotes "Your connection is now Private; this file was checked for Public\. Refresh Crew and drop the file again\.", which is not how/
  );
  // A family whose strings are gone from the code fails instead of passing.
  assertCaught(
    { [DIALOGS_COPY]: (text) => text.replaceAll('Use the key file’s', 'Give the key file’s') },
    'app-sentences',
    /found no the Identity file note/
  );
});

test('app-sentences: the manual quotes what Crew says while it connects by itself', () => {
  const ONBOARDING_COPY = 'ui/desktop/src/components/crew/onboarding/copy.ts';
  const ACCESS_COPY = 'ui/desktop/src/components/crew/access/copy.ts';
  // The sentence of an earlier release, as the page still had it after the code changed.
  assertCaught(
    {
      [TROUBLE]: swap(
        '"Crew has been reconnecting by itself since {time}. Nothing reaches the workspace until it connects. You can connect now instead."',
        '"The connection dropped, and Crew has been dialling it again by itself since {time}."'
      ),
    },
    'app-sentences',
    /connections-and-troubleshooting\.md does not quote the re-dial state/
  );
  // Each sentence of the offline screen has its place.
  for (const quoted of [
    '"Crew keeps trying by itself. If your institution needs a VPN, check that it is on."',
    '"{server} did not finish the last sign-in. It may be waiting for your approval, so Crew waits for you to connect."',
    '"An identity check failed, so Crew waits for you. Connect to see what it found."',
  ]) {
    assertCaught(
      { [TROUBLE]: swap(quoted, 'something else') },
      'app-sentences',
      /connections-and-troubleshooting\.md does not quote the offline screen's sentences/
    );
  }
  // The code rewords one and the manual keeps the old words.
  assertCaught(
    { [ONBOARDING_COPY]: swap('check that it is on.', 'connect to it first.') },
    'app-sentences',
    /quotes "Crew keeps trying by itself\. If your institution needs a VPN, check that it is on\.", which is not how/
  );
  assertCaught(
    { [ACCESS_COPY]: swap("'Crew is reconnecting by itself.'", "'Crew is reconnecting by itself now.'") },
    'app-sentences',
    /agents-and-chat-access\.md quotes "Crew is reconnecting by itself\.", which is not how/
  );
});

test('data-paths: every folder Crew writes on a member computer has a row (T3-DOC-2)', () => {
  const ADMINISTRATION = 'docs/crew/administration.md';
  // The table as the live check found it: no task records, receipts or task folder.
  assertCaught(
    {
      [ADMINISTRATION]: (text) =>
        text
          .split('\n')
          .filter(
            (line) =>
              !line.startsWith('| `~/.local/state/biorouter/crew/` |') &&
              !line.startsWith('| `~/.local/share/biorouter/crew/tasks/` |')
          )
          .join('\n'),
    },
    'data-paths',
    /has no row for ~\/\.local\/state\/biorouter\/crew\/runs\.json/
  );
  // A folder the code starts writing later needs a row too.
  assertCaught(
    {
      'crates/biorouter-server/src/routes/crew.rs': swap(
        '.join("crew")\n        .join("tasks")',
        '.join("crew-tasks")'
      ),
    },
    'data-paths',
    /has no row for ~\/\.local\/share\/biorouter\/crew-tasks/
  );
  // A reader that finds no paths fails instead of passing.
  assertCaught(
    Object.fromEntries(
      [
        'crates/biorouter/src/crew',
        'crates/biorouter-server/src/crew',
        'crates/biorouter-server/src/routes',
      ].flatMap((dir) =>
        real
          .list(dir)
          .filter((name) => name.endsWith('.rs'))
          .map((name) => [`${dir}/${name}`, (text) => text.replaceAll('Paths::', 'Dirs::')])
      )
    ),
    'data-paths',
    /update this reader/
  );
});

test('work-folder: the manual says what a command in the work folder cannot do (T3-DOC-5)', () => {
  // The agents page as the live check found it: no word of the sandbox.
  assertCaught(
    {
      [AGENTS]: (text) =>
        text.replace(/## Work in the remote work folder\n[\s\S]*?(?=## Refusals)/, ''),
    },
    'work-folder',
    /agents-and-chat-access\.md does not say that a work-folder command has no network/
  );
  assertCaught(
    {
      'docs/crew/administration.md': (text) =>
        text
          .split('\n')
          .filter((line) => !line.startsWith('| What one agent command can reach |'))
          .join('\n'),
    },
    'work-folder',
    /administration\.md does not say that a work-folder command has no other processes/
  );
  // The sandbox lets a command open a socket: the manual's "no network" is then wrong.
  assertCaught(
    {
      'crates/biorouter-crew/src/remote.rs': swap(
        '        libc::SYS_execve,\n',
        '        libc::SYS_execve,\n        libc::SYS_socket,\n'
      ),
    },
    'work-folder',
    /says a work-folder command has no network, but .* now allows it/
  );
  // A reader that finds no allow list fails instead of passing.
  assertCaught(
    {
      'crates/biorouter-crew/src/remote.rs': (text) =>
        text.replace('\nfn confine(', '\nfn confine_command('),
    },
    'work-folder',
    /update this reader/
  );
});

test('rustLiterals reads a \\u{…} escape as its character', () => {
  assert.deepEqual(rustLiterals('fn f() { g("has \\u{201c}{}\\u{201d} here"); }'), [
    'has “{}” here',
  ]);
});

test('app-sentences: the joining page quotes the damaged-invitation note and both join conflicts whole (T3-DOC-4)', () => {
  const JOINING = 'docs/crew/joining-a-workspace.md';
  // The rows as the live check found them: a quote cut short, and one answer for two sentences.
  assertCaught(
    {
      [JOINING]: (text) =>
        text.replace(
          /^\| "This invitation is incomplete or was changed\..*$/m,
          '| "This invitation is incomplete…" | Email or chat may have wrapped the `brcrew1:` line or cut it short. Paste the whole message again, or ask your host to send it as an attachment. |'
        ),
    },
    'app-sentences',
    /joining-a-workspace\.md does not quote the damaged-invitation note .* to the end of a sentence/
  );
  assertCaught(
    {
      [JOINING]: (text) =>
        text
          .replace(
            /^\| "This computer already has “chen-lab” for this workspace, signing in.*\n/m,
            ''
          )
          .replace(
            /^\| "This computer already has “chen-lab” for this workspace\. Change it.*$/m,
            '| "This computer already has “chen-lab” for this workspace…" | Choose **Open chen-lab**. |'
          ),
    },
    'app-sentences',
    /does not quote the daemon's join conflicts .* "This computer already has “\{\}” for this workspace, signing in as another account/
  );
  // The app rewords the note and the manual keeps the old words.
  assertCaught(
    {
      'ui/desktop/src/components/crew/onboarding/copy.ts': swap(
        "'This invitation is incomplete or was changed. Paste",
        "'This invitation is incomplete or damaged. Paste"
      ),
    },
    'app-sentences',
    /quotes "This invitation is incomplete or was changed\. Paste the whole message again, or ask your host to send it again\.", which is not how/
  );
});

test('saysTemplate never takes a name alone for the opening of a template that starts with one', () => {
  const template = "{}'s host key isn't in your ~/.ssh/known_hosts yet. Add it.";
  assert.ok(!saysTemplate('crew_ssh_host_key_unknown', template));
  assert.ok(saysTemplate("localhost's host key isn't in your ~/.ssh/known_hosts yet.", template));
  assert.ok(saysTemplate("localhost's host key isn't…", template));
});

test('command line: same-host rows, the codes the command line gives, and its new sentences (T3-DOC-3)', () => {
  // The SSH rows as the live check found them: a member on the server sent to IT.
  assertCaught(
    {
      [COMMAND_LINE]: (text) =>
        text
          .replace(/ For a login on this machine, the sentence is ``Couldn't sign in[^|]*\|/, ' |')
          .replace(
            / For a login on this machine, the sentence is ``localhost's host key[^|]*\|/,
            ' |'
          ),
    },
    'ssh-codes',
    /row for `crew_ssh_key_refused` does not quote what a login on this machine gets/
  );
  // A code the command line gives, missing from the page.
  assertCaught(
    {
      [COMMAND_LINE]: (text) =>
        text
          .split('\n')
          .filter((line) => !line.startsWith('| `crew_connection_required` |'))
          .join('\n'),
    },
    'refusal-codes',
    /never names the command line's code `crew_connection_required`/
  );
  // One the command line starts to give later needs a row too.
  assertCaught(
    {
      'crates/biorouter-cli/src/commands/crew/mod.rs': (text) =>
        text.replace(
          'const CONNECTION_REQUIRED: &str',
          'const SOMETHING_NEW: &str = "crew_something_new";\nconst CONNECTION_REQUIRED: &str'
        ),
    },
    'refusal-codes',
    /never names the command line's code `crew_something_new`/
  );
  // The 64 KB refusal, unquoted, and then reworded in the code.
  assertCaught(
    {
      [COMMAND_LINE]: swap(
        'A longer one is refused before anything is sent, with ``Messages can be up to 64 KB. Save the text to a file and share it with biorouter crew files upload.`` (exit',
        'A longer one is refused before anything is sent (exit'
      ),
    },
    'app-sentences',
    /does not quote the command line's the refusal of a message over 64 KB/
  );
  assertCaught(
    {
      'crates/biorouter-cli/src/commands/crew/output.rs': swap(
        'Messages can be up to 64 KB. Save the text to a file',
        'Messages can be up to 64 KB. Put the text in a file'
      ),
    },
    'app-sentences',
    /quotes "Messages can be up to 64 KB\. Save the text to a file and share it with biorouter crew files upload\.", which is not how/
  );
  // The join paragraph without --replace: the refusal the live check met, with no way out.
  assertCaught(
    {
      [COMMAND_LINE]: (text) =>
        text.replace(/\n\nAn invitation names one server account\.[^\n]*/, ''),
    },
    'app-sentences',
    /does not quote the command line's join conflicts .* "This computer already has \{name\} for this workspace, signing in as another account, and it has never connected\. Run it again with --replace/
  );
});

test('troubleshooting: a server that stopped saving, a restarted background service, hidden characters and a paused upload (T3-DOC-6)', () => {
  // The pages as the live check found them, one gap at a time.
  assertCaught(
    {
      [TROUBLE]: (text) =>
        text
          .replace(
            /\n## A server that stopped saving\n[\s\S]*?(?=\n## Messages and what to do)/,
            ''
          )
          .replace(/^\| "Connected" with "The workspace server has stopped saving.*\n/m, ''),
    },
    'app-sentences',
    /does not quote the stopped-saving sentence/
  );
  assertCaught(
    {
      [TROUBLE]: (text) =>
        text.replace(
          /^\| "Biorouter lost its connection to its background service, so Crew.*\n/m,
          ''
        ),
    },
    'app-sentences',
    /does not quote the background-service note/
  );
  assertCaught(
    {
      [MESSAGES]: (text) =>
        text.replace(/^\| A name with an invisible or formatting character.*\n/m, ''),
    },
    'app-sentences',
    /does not quote the hidden-character refusal/
  );
  assertCaught(
    {
      [MESSAGES]: (text) =>
        text.replaceAll('"The workspace server couldn’t save it"', 'a full server'),
    },
    'pause-reasons',
    /does not list the pause reason "The workspace server couldn't save it"/
  );
  // The app rewords the bar and the manual keeps the old words.
  assertCaught(
    {
      'ui/desktop/src/components/crew/channel/copy.ts': swap(
        "serverStorage: 'The workspace server has stopped saving changes.",
        "serverStorage: 'The workspace server has stopped saving new changes."
      ),
      [CLI_OUTPUT_RS]: (text) =>
        text.replace(
          '"The workspace server has stopped saving changes.',
          '"The workspace server has stopped saving new changes.'
        ),
    },
    'app-sentences',
    /quotes "The workspace server has stopped saving changes\. Reading still works\.", which is not how/
  );
});

test('agents page: a chat grant includes the work folder, as the Chat access pane says (T3-DOC-5)', () => {
  // The /crew steps as the live check found them: no word of the folder the chat receives.
  assertCaught(
    {
      [AGENTS]: (text) =>
        text.replace(
          / If your connection has a \*\*Remote work folder\*\* and the model is not public, the chat gets the folder too, and the pane lists it: [^\n]*? is on\./,
          ''
        ),
    },
    'app-sentences',
    /does not quote the Chat access pane's work folder lines/
  );
  assertCaught(
    {
      [AGENTS]: (text) =>
        text.replace(
          / The switch in \*\*Connection settings…\*\* says so too: "Commands run with no network[^"]*"/,
          ''
        ),
    },
    'app-sentences',
    /does not quote the work folder switch's help/
  );
});

test('command line: Privacy settings says a connection under another institution is refused (T3-DOC-3)', () => {
  assertCaught(
    {
      [COMMAND_LINE]: (text) =>
        text.replace(
          /A Private connection's institution must be the workspace's[^`]*``[^`]*`` \([^)]*\)\. /,
          ''
        ),
    },
    'app-sentences',
    /command-line\.md does not quote the institution refusal/
  );
  // The daemon rewords it and the page keeps the old words.
  assertCaught(
    {
      'crates/biorouter/src/crew/institution.rs': swap(
        'belongs to {theirs}. Use {theirs} here.',
        'belongs to {theirs}. Choose {theirs} instead.'
      ),
      'ui/desktop/src/components/crew/dialogs/copy.ts': swap(
        'belongs to ${institution}. Use ${institution} here.',
        'belongs to ${institution}. Choose ${institution} instead.'
      ),
    },
    'app-sentences',
    /quotes "This connection is for stanford, but lab belongs to ucsf\. Use ucsf here\.", which is not how/
  );
});

test('allow-button: the Allow button is named as the pane labels it', () => {
  assertCaught(
    {
      [AGENTS]: swap(
        '5. Read what the pane lists under "“Plot review” will be able to" ("This chat will be able to" when the title is unknown), then choose **Allow**.',
        '5. Choose **Allow “Plot review” to read and post in #methods** (**Allow this conversation to read and post here** when the title is unknown).'
      ),
    },
    'allow-button',
    /agents-and-chat-access\.md names an Allow button that carries the chat/
  );
  assertCaught(
    {
      [LANDING]: swap(
        'then choose <strong>Allow</strong>. The pane shows',
        'Choose <strong>Allow “{chat title}” to read and post in #methods</strong>. The pane shows'
      ),
    },
    'allow-button',
    /landing\/docs\.html#crew names an Allow button/
  );
});

test('app-sentences: the agents page quotes the refusal to make a Crew chat public', () => {
  assertCaught(
    {
      [AGENTS]: (text) =>
        text.replace(
          / \*\*Make this chat public\*\* in the chat history is refused with "[^"]*"/,
          ''
        ),
    },
    'app-sentences',
    /does not quote the refusal to make a Crew chat public/
  );
});

test('reconnect-timing: the pages say how soon Crew tries again, and quote each reconnect sentence (T3-DOC-6)', () => {
  // The member row as the live check found it: "ask your host", with no time.
  assertCaught(
    {
      [TROUBLE]: (text) =>
        text
          .replace(
            /Otherwise, the screen says "The workspace server isn’t running\.[^|]*\|/,
            'Otherwise, ask your host to start Crew. Crew connects by itself once it runs. |'
          )
          .replace(/ A member reads "The workspace server isn’t running\.[^"]*"/, ''),
    },
    'app-sentences',
    /troubleshooting\.md does not quote the stopped-server sentence for a member/
  );
  // The old member sentence, back in a quote.
  assertCaught(
    {
      'docs/crew/joining-a-workspace.md': (text) =>
        text.replace(
          'Once Alice Chen starts Crew, this computer connects by itself within a few minutes, or you can connect now.',
          'Ask Alice Chen to start Crew.'
        ),
    },
    'app-sentences',
    /quotes "The workspace server isn’t running\. Ask Alice Chen to start Crew\.", which is not how/
  );
  // The timing, gone from the page, or changed in the keepalive.
  assertCaught(
    { [TROUBLE]: (text) => text.replaceAll('every 30 seconds', 'regularly') },
    'reconnect-timing',
    /does not say Crew tries again "every 30 seconds"/
  );
  assertCaught(
    {
      'crates/biorouter/src/crew/keepalive.rs': swap(
        'broker_down_every: Duration::from_secs(30),',
        'broker_down_every: Duration::from_secs(15),'
      ),
    },
    'reconnect-timing',
    /does not say Crew tries again "every 15 seconds"/
  );
  // The longer reconnect sentence the daemon now gives, unquoted.
  assertCaught(
    {
      [COMMAND_LINE]: (text) =>
        text.replace(/When the next try is further off, it says when, such as `[^`]*` /, ''),
    },
    'daemon-sentences',
    /command-line\.md does not quote the crew_reconnecting sentence .* in about \{when\}/
  );
});

// Crew tries for as long as the person wants the workspace connected. Every page once said it gave
// up after an hour, so a person whose laptop slept overnight had no reason to wait for it.
test('a page that still promises an hour fails', () => {
  const says = (sentence) => (text) => `${text}\n\n${sentence}\n`;
  const promises = {
    [TROUBLE]: [
      'After a network drop, the background service reconnects by itself for up to an hour, and your channels come back.',
      '- A network outage longer than an hour.',
      'Check that you are online. Crew keeps trying for an hour.',
    ],
    [COMMAND_LINE]: ['After a drop, the daemon tries every 5 minutes, for up to an hour.'],
    'docs/crew/hosting-a-workspace.md': [
      "Members' Crew tries again by itself every few minutes for an hour, so it reconnects soon.",
    ],
    'docs/crew/design/cli-guide.md': [
      'While the last try found no server, it tries every 30 s instead, for the same hour.',
    ],
  };
  for (const [page, sentences] of Object.entries(promises)) {
    for (const sentence of sentences) {
      assertCaught(
        { [page]: says(sentence) },
        'reconnect-timing',
        new RegExp(`${page.split('/').pop()} says Crew stops trying after an hour`)
      );
    }
  }
  assertCaught(
    {
      'landing/docs.html': swap(
        '<h2 id="crew-troubleshooting">',
        '<p>After a network drop, Crew reconnects by itself for up to an hour.</p>\n<h2 id="crew-troubleshooting">'
      ),
    },
    'reconnect-timing',
    /docs\.html#crew says Crew stops trying after an hour/
  );
  // The hours that are true: what a chat's access lasts, and the one workspace Crew does give up.
  const kept = overlay(
    {
      [TROUBLE]: says(
        'A chat keeps its access for an hour. A workspace that has never connected on this computer is tried for an hour.'
      ),
    },
    fixed
  );
  assert.deepEqual(failuresOf(kept, 'reconnect-timing'), failuresOf(fixed, 'reconnect-timing'));
});

test('reconnect-timing: the slow gaps of a server that closes the connection are the ones the keeper keeps', () => {
  for (const gap of ['every 10 minutes', 'every 30 minutes']) {
    assertCaught(
      { [TROUBLE]: (text) => text.replaceAll(gap, 'now and then') },
      'reconnect-timing',
      new RegExp(`does not say Crew tries again "${gap}"`)
    );
  }
  assertCaught(
    {
      'crates/biorouter/src/crew/keeper.rs': swap(
        'closed_late_every: 30 * MINUTE,',
        'closed_late_every: 45 * MINUTE,'
      ),
    },
    'reconnect-timing',
    /does not say Crew tries again "every 45 minutes"/
  );
  assertCaught(
    {
      'crates/biorouter/src/crew/keeper.rs': swap(
        'closed_delays: [Duration::from_secs(30), 2 * MINUTE,',
        'closed_delays: [Duration::from_secs(20), 4 * MINUTE,'
      ),
    },
    'reconnect-timing',
    /does not say Crew tries again "After 20 seconds, then 4 minutes and 8 minutes later"/
  );
});

test('source-line: the agents page quotes the source line for a work-folder file as the daemon writes it (T3-DOC-5)', () => {
  // The result table as the live check found it: no work-folder form.
  assertCaught(
    {
      [AGENTS]: (text) =>
        text
          .replace(/^\| A file in the remote work folder \|.*\n/m, '')
          .replace(/^\| Shared files and work-folder files \|.*\n/m, '')
          .replace(
            / or ``Source: `samples_result\.txt` from the remote work folder on hpc\.``/,
            ''
          ),
    },
    'source-line',
    /does not quote a source line naming a work-folder file/
  );
  // The daemon rewords the line and the page keeps the old words.
  assertCaught(
    {
      'ui/desktop/src/components/crew/daemonSourceLine.cases.json': (text) =>
        text.replaceAll(
          '` from the remote work folder on hpc',
          '`, read from the remote work folder on hpc'
        ),
    },
    'source-line',
    /quotes "Source: `samples_result\.txt` from the remote work folder on hpc\.", which no case/
  );
});

test('app-sentences: the download refusal for a path through a link is quoted as the daemon writes it (T3-DOC-6)', () => {
  assertCaught(
    {
      [MESSAGES]: (text) =>
        text.replace(/^\| "\/Users\/bob\/shared goes through a link\..*\n/m, ''),
    },
    'app-sentences',
    /messages-and-files\.md does not quote the refusal of a path through a link/
  );
  assertCaught(
    {
      'crates/biorouter-server/src/crew/local_files.rs': (text) =>
        text.replaceAll(
          'goes through a link. Choose the folder it points to,',
          'goes through a link. Save in'
        ),
    },
    'app-sentences',
    /quotes "\/Users\/bob\/shared goes through a link\. Choose the folder it points to, \/Volumes\/lab\/shared\.", which is not how/
  );
});

// The drop flow's fix as the T3-DOC-6 round-2 review asks for it: a code of its own for a name
// with hidden characters, worded from the name this process read, as the daemon words it.
const DAEMON_INVISIBLE =
  '“{name}” has an invisible or formatting character in its name. Rename the file, then share it again.';
const wordInvisible =
  (sentence = DAEMON_INVISIBLE) =>
  (text) =>
    [
      swap(
        "export const CREW_FOLDER_SHARED = 'crew_folder_shared';",
        "export const CREW_FOLDER_SHARED = 'crew_folder_shared';\n" +
          "export const CREW_FILE_NAME_INVISIBLE = 'crew_file_name_invisible';"
      ),
      swap(
        '    case CREW_FOLDER_SHARED:\n',
        '    case CREW_FILE_NAME_INVISIBLE:\n' +
          "      return crewShareCopy.nameInvisible(visibleText(name) || 'This file');\n" +
          '    case CREW_FOLDER_SHARED:\n'
      ),
      swap(
        '  daemonRefused: (name: string) =>',
        `  nameInvisible: (name: string) =>\n    \`${sentence.replace('{name}', '$' + '{name}')}\`,\n` +
          '  daemonRefused: (name: string) =>'
      ),
    ].reduce((source, edit) => edit(source), text);
/** The files page's note that a dragged file gets the general note instead. */
const withoutDragNote = swap(
  ' A file you drag or paste in gets the general note "Crew couldn\'t take …" instead; rename it the same way.',
  ''
);

test('drop-refusals: the files page says what a dropped file with a hidden-character name shows (T3-DOC-6)', () => {
  // The note taken out while a drop still gets the general note.
  assertCaught(
    { [MESSAGES]: withoutDragNote },
    'drop-refusals',
    /whose crewFileRefusal does not word crew_file_name_invisible; word the code there/
  );
  // The drop flow words the code, and the page still sends a drag to the general note, in
  // quotes or in words.
  assertCaught(
    { [SHARE_PATH]: wordInvisible() },
    'drop-refusals',
    /now words crew_file_name_invisible; delete that sentence/
  );
  assertCaught(
    {
      [SHARE_PATH]: wordInvisible(),
      [MESSAGES]: swap(
        'gets the general note "Crew couldn\'t take …" instead',
        'gets a general note instead'
      ),
    },
    'drop-refusals',
    /delete that sentence/
  );
  // A drop that fell back to the daemon's own sentence would show it for every code.
  assertCaught(
    {
      [SHARE_PATH]: swap(
        '}) ?? crewShareCopy.daemonRefused(shownName)',
        '}) ?? daemonRefusalSentence(answer.body) ?? crewShareCopy.daemonRefused(shownName)'
      ),
    },
    'drop-refusals',
    /delete that sentence/
  );
  // The reader fails rather than passing when the code it reads has moved.
  assertCaught(
    { [SHARE_PATH]: (text) => text.replaceAll('crewFileRefusal', 'crewRefusal') },
    'drop-refusals',
    /could not read the codes crewFileRefusal words/
  );
  assertCaught(
    { [SHARE_PATH]: (text) => text.replaceAll("Crew couldn't take", 'Crew could not take') },
    'drop-refusals',
    /could not read the general note/
  );
  assertCaught(
    {
      'crates/biorouter-server/src/crew/local_files.rs': (text) =>
        text.replace('pub const FILE_NAME_INVISIBLE_CODE', 'pub const NAME_INVISIBLE_CODE'),
    },
    'drop-refusals',
    /has no FILE_NAME_INVISIBLE_CODE/
  );
  // The fix and the page together: the page quotes the one sentence, and nothing else fails.
  const fixedDrop = overlay({ [SHARE_PATH]: wordInvisible(), [MESSAGES]: withoutDragNote }, fixed);
  assert.deepEqual(checkCrewManual(fixedDrop), comparisonFailures(fixed));
  // The same with the arm written as a block behind a label that falls through to it.
  const blockArm = (text) =>
    wordInvisible()(text).replace(
      "    case CREW_FILE_NAME_INVISIBLE:\n      return crewShareCopy.nameInvisible(visibleText(name) || 'This file');\n",
      "    case CREW_FILE_NAME_INVISIBLE:\n    case 'crew_file_name_unshown': {\n" +
        "      const shown = visibleText(name) || 'This file';\n" +
        '      return crewShareCopy.nameInvisible(shown);\n    }\n'
    );
  assert.match(blockArm(real.read(SHARE_PATH)), /case 'crew_file_name_unshown': \{/);
  assert.deepEqual(
    failuresOf(
      overlay({ [SHARE_PATH]: blockArm, [MESSAGES]: withoutDragNote }, fixed),
      'drop-refusals'
    ),
    []
  );
  // The drop flow's copy in other words than the daemon's: the page quotes what a drop gets, so
  // the two cannot drift apart with the page quoting only the daemon's.
  const otherWords = '“{name}” has an invisible character. Rename it and share it again.';
  assertCaught(
    { [SHARE_PATH]: wordInvisible(otherWords), [MESSAGES]: withoutDragNote },
    'drop-refusals',
    /row does not quote, to the end of a sentence, what a file dropped in gets from crewFileRefusal .*: "“\{name\}” has an invisible character\. Rename it and share it again\."/
  );
  // With the daemon's opening words and another ending, the hidden-character family holds both.
  const otherEnding =
    '“{name}” has an invisible or formatting character in its name. Rename it first.';
  for (const rule of ['drop-refusals', 'app-sentences']) {
    assertCaught(
      { [SHARE_PATH]: wordInvisible(otherEnding), [MESSAGES]: withoutDragNote },
      rule,
      /Rename it first\."/
    );
  }
  // An arm the reader cannot follow fails rather than passing.
  assertCaught(
    {
      [SHARE_PATH]: (text) =>
        wordInvisible()(text).replace(
          "return crewShareCopy.nameInvisible(visibleText(name) || 'This file');",
          'return invisibleNameSentence(name);'
        ),
      [MESSAGES]: withoutDragNote,
    },
    'drop-refusals',
    /could not read the sentence crewFileRefusal gives crew_file_name_invisible/
  );
});

test('dashes: an em or en dash anywhere in docs/crew is refused', () => {
  assertCaught(
    { 'docs/crew/design/naming-design.md': (text) => `${text}\nA range, 1\u201364.\n` },
    'dashes',
    /naming-design\.md:\d+ uses an em or en dash/
  );
  assertCaught(
    {
      [TROUBLE]: (text) =>
        text.replace('## Connect and disconnect', '## Connect \u2014 and disconnect'),
    },
    'dashes',
    /connections-and-troubleshooting\.md:\d+ uses an em or en dash/
  );
});

test("account-sentences: the first pass's words, written from the design, are refused (account ownership)", () => {
  const JOINING_PAGE = 'docs/crew/joining-a-workspace.md';
  const ACCOUNT_COPY = 'ui/desktop/src/components/crew/account/copy.ts';
  const TOOL_HOST = 'crates/biorouter-server/src/routes/crew_tools/mod.rs';
  const AGENT_ROUTES = 'crates/biorouter-server/src/routes/agent.rs';
  // The badge, buttons and card answer the first pass named, which no screen shows. The badge
  // read "This device" until the fix wave of 2026-11 renamed it; the old name is refused now.
  assertCaught(
    { [PRIVACY]: (text) => text.replaceAll('**This computer**', '**This device**') },
    'account-sentences',
    /privacy-and-security\.md does not name the control .* shows as \*\*This computer\*\*/
  );
  assertCaught(
    { [HOSTING]: (text) => text.replaceAll('**Open it on this computer**', '**Open**') },
    'account-sentences',
    /hosting-a-workspace\.md does not name the control .* shows as \*\*Open it on this computer\*\*/
  );
  assertCaught(
    { [AGENTS]: (text) => text.replaceAll('**Allow once**', '**Allow**') },
    'account-sentences',
    /agents-and-chat-access\.md does not name the control .* shows as \*\*Allow once\*\*/
  );
  // A quote of the chat's refusal in other words than the code's.
  assertCaught(
    {
      [AGENTS]: swap(
        '| "This chat uses a public model, so it can\'t read this workspace as you. Its connection and the workspace both have to be Public. Choose a private model to read it." |',
        '| "This chat uses a public model, so it can\'t read this workspace. Choose a private model." |'
      ),
    },
    'account-sentences',
    /quotes "This chat uses a public model, so it can't read this workspace\. Choose a private model\.", which is not how PUBLIC_MODEL_READ/
  );
  // The code rewords a bar note and the manual keeps the old words.
  assertCaught(
    {
      [ACCOUNT_COPY]: swap(
        'This computer no longer has its key for ${workspace}.',
        'This computer has lost its key for ${workspace}.'
      ),
    },
    'account-sentences',
    /joining-a-workspace\.md quotes "This computer no longer has its key for \{workspace\}\.", which is not how the Add this computer again notes/
  );
  // A page a reader is sent to drops a sentence it must quote.
  assertCaught(
    {
      [JOINING_PAGE]: swap(
        ' Crew says "Two people host a workspace named chen-lab here.", with "Check the host before you open one." behind its info icon, and names each host in the list.',
        ' Crew names each host in the list.'
      ),
    },
    'account-sentences',
    /joining-a-workspace\.md does not quote Open a workspace on a server's note for two hosts of one name/
  );
  // A control renamed in the code, and the manual still names the old one.
  assertCaught(
    {
      [ACCOUNT_COPY]: swap(
        "confirmAction: 'Remove computer',",
        "confirmAction: 'Revoke computer',"
      ),
    },
    'account-sentences',
    /account\/copy\.ts no longer shows "Remove computer"/
  );
  // A constant reworded in the code fails every quote of its old words.
  assertCaught(
    {
      [AGENT_ROUTES]: swap(
        "so they run only in a chat's own turn, where their approval cards can be shown.",
        'so they run only inside a chat.'
      ),
    },
    'account-sentences',
    /agents-and-chat-access\.md quotes "crew__read and crew__change act as you, so they run only in a chat's own turn/
  );
  // A family whose words are gone from the code fails instead of passing.
  assertCaught(
    {
      [TOOL_HOST]: swap(
        '"Let this chat read {workspace} as you\\nIt can then read',
        '"Allow this chat to read {workspace} as you\\nIt can then read'
      ),
    },
    'account-sentences',
    /found no the read-consent card's first line/
  );
});

test('Crew shell refusal and manual describe conditional approval in chat', () => {
  const source = real.read('crates/biorouter-cli/src/commands/crew/mod.rs');
  const refusal = rustStrConst(source || '', 'USE_CREW_CHANGE');
  assert.match(refusal, /Use crew__change in the chat\. Crew asks for approval when needed\.$/);
  for (const page of [AGENTS, COMMAND_LINE]) {
    assert.ok(real.read(page)?.includes(refusal), page + ' must quote the Crew shell refusal');
  }
});

test('account-sentences: the words the 2026-11 fix wave replaced are refused (account ownership)', () => {
  const TOOL_HOST = 'crates/biorouter-server/src/routes/crew_tools/mod.rs';
  const ONBOARDING_COPY = 'ui/desktop/src/components/crew/onboarding/copy.ts';
  // The consent card's old second line, as the first pass of the manual quoted it.
  assertCaught(
    {
      [AGENTS]: swap(
        '"It can then read what you see in chen-lab on lab.example.edu (messages, files, names and the context document), and the chat asks when a change needs your approval. Take this back in this chat\'s Crew bar, or with biorouter crew grants revoke 20260924_2 --reads."',
        '"It can then read what you see in chen-lab on lab.example.edu: messages, files, names and the context document, until you take this back with biorouter crew grants revoke. It changes nothing; every change still asks you."'
      ),
    },
    'account-sentences',
    /agents-and-chat-access\.md quotes "It can then read what you see in chen-lab on lab\.example\.edu: messages/
  );
  // A matching direct request can authorize a change without a second prompt.
  assertCaught(
    {
      [AGENTS]: swap(
        'the chat asks when a change needs your approval',
        'every change still asks you first'
      ),
    },
    'account-sentences',
    /agents-and-chat-access\.md quotes "It can then read .*every change still asks you first/
  );
  // The consent lasts, so its button is not "once".
  assertCaught(
    { [AGENTS]: (text) => text.replaceAll('**Allow**', '**Allow once**') },
    'account-sentences',
    /agents-and-chat-access\.md does not name the control .* shows as \*\*Allow\*\*/
  );
  // A decline the code rewords, and the manual keeps the old words.
  assertCaught(
    {
      [TOOL_HOST]: swap(
        'READ_DECLINED: &str = "The person declined. Nothing was read.";',
        'READ_DECLINED: &str = "The person declined. Nothing was read here.";'
      ),
    },
    'account-sentences',
    /quotes "The person declined\. Nothing was read\.", which is not how READ_DECLINED/
  );
  // The question for a count the server could not give, reworded in the code.
  assertCaught(
    {
      [ONBOARDING_COPY]: swap(
        "'Other people may be connected. Their running agent commands will stop.'",
        "'Other people may be connected. Their running agent commands end.'"
      ),
    },
    'account-sentences',
    /joining-a-workspace\.md quotes "Other people may be connected\. Their running agent commands will stop\."/
  );
  // The page a host is sent to drops the host's own sentence for a refused rename.
  assertCaught(
    {
      [HOSTING]: swap(
        ' such as "Crew can\'t follow this account\'s new name, @achen, because @AChen already uses it in chen-lab. Rename the account back to @alice on the server and remove @AChen from chen-lab before renaming it again."',
        ''
      ),
    },
    'account-sentences',
    /hosting-a-workspace\.md does not quote the host's refused rename/
  );
  // The command line's invitation line on a server that knows accounts, gone from its page.
  assertCaught(
    {
      'docs/crew/command-line.md': swap(
        ' and `enroll invite` ends with ``@bob joins as soon as they open the workspace. There is no code to approve.``',
        ''
      ),
    },
    'account-sentences',
    /command-line\.md does not quote the account invitation's last line/
  );
});

test('account-sentences: the desktop says "computer", and its "device" words are refused (2026-11)', () => {
  // The new-computer notice, quoted in the words it had before.
  assertCaught(
    {
      [PRIVACY]: swap(
        '"New computer on your account: {fingerprint}, added {date} by signing in to the server."',
        '"A new device was added to your account on {date}.", followed by "Its fingerprint is {fingerprint}."'
      ),
    },
    'account-sentences',
    /privacy-and-security\.md quotes "A new device was added to your account on \{date\}\.", which is not how the new-computer notice/
  );
  assertCaught(
    {
      [PRIVACY]: swap(
        '"{count} new computers on your account."',
        '"{count} new devices were added to your account."'
      ),
    },
    'account-sentences',
    /quotes "\{count\} new devices were added to your account\.", which is not how the new-computer notice/
  );
  // The notice's second sentence, gone since it says how a computer was added in its first.
  assertCaught(
    {
      [PRIVACY]: swap(
        ' by signing in to the server.", or says ',
        '." and "It signed in to the server as you.", or says '
      ),
    },
    'account-sentences',
    /privacy-and-security\.md quotes "It signed in to the server as you\.", which is not how the new-computer notice/
  );
  // The page the notice sends a reader to stops quoting it.
  assertCaught(
    {
      [PRIVACY]: (text) =>
        text
          .replace(
            ', such as "New computer on your account: {fingerprint}, added {date} by signing in to the server.", or says ',
            ', or a count '
          )
          .replace('"{count} new computers on your account." for several', 'for several'),
    },
    'account-sentences',
    /privacy-and-security\.md does not quote the new-computer notice/
  );
  // The Keys dialog's button, named as it read before.
  assertCaught(
    { [PRIVACY]: (text) => text.replaceAll('**Remove computer**', '**Remove device**') },
    'account-sentences',
    /privacy-and-security\.md does not name the control .* shows as \*\*Remove computer\*\*/
  );
  // The command line words its status line its own way, and its page quotes that.
  assert.deepEqual(
    failuresOf(fixed, 'account-sentences').filter((failure) =>
      failure.includes('command-line.md quotes "New computer on your account')
    ),
    []
  );
});

test('host-key-retry: the page says the retry after a server key reuses the approval (2026-11 review)', () => {
  const HOST = 'crates/biorouter-server/src/routes/crew_tools/mod.rs';
  const NOW =
    "- After you add a server's key, the chat tries the step once more. A change you allowed is not asked again for that one try:";
  // The line the review found: it told the person to allow the same change twice.
  assertCaught(
    {
      [AGENTS]: (text) =>
        text.replace(
          /- After you add a server's key, the chat tries the step once more\.[^\n]*/,
          "- After you add a server's key, the chat tries the step once more. If that step's card shows again, choose **Allow once** again."
        ),
    },
    'host-key-retry',
    /must say a change you allowed is not asked again/
  );
  // The page stops saying the step is tried once more at all.
  assertCaught(
    {
      [AGENTS]: (text) =>
        text.replace(
          /- After you add a server's key, the chat tries the step once more\.[^\n]*\n/,
          ''
        ),
    },
    'host-key-retry',
    /does not say that the chat tries a step once more/
  );
  // The host stops taking the approval: the page's promise is then wrong.
  assertCaught(
    {
      [HOST]: swap(
        'if allowed_for_this_retry(&shown, Instant::now()) {',
        'if false && allowed_for_this_retry(&shown, Instant::now()) {'
      ),
    },
    'host-key-retry',
    /no longer calls allowed_for_this_retry/
  );
  // A host whose retry approval the reader cannot find fails instead of passing.
  assertCaught(
    {
      [HOST]: (text) => text.replaceAll('fn allowed_for_this_retry(', 'fn approval_for_retry('),
    },
    'host-key-retry',
    /update this rule/
  );
  assert.ok((real.read(AGENTS) || '').includes(NOW));
});

test('standalone-contract: phase 2E cannot require a worker call from a hidden run', () => {
  assertCaught(
    {
      'biorouter-self-test.yaml': (text) => text.replace(
        /(## PHASE 2E:[^\n]*)/,
        '$1\n     Require `request_count=1` and `exact_denial=true`.'
      ),
    },
    'standalone-contract',
    /obsolete worker request contract/
  );
});

test('standalone-contract: native roster and forged denial limits remain explicit', () => {
  assertCaught(
    {
      'biorouter-self-test.yaml': (text) => text.replace(
        /effective_model_roster=NOT OBSERVABLE/g,
        'effective_model_roster=PASS'
      ),
    },
    'standalone-contract',
    /effective_model_roster=NOT OBSERVABLE/
  );
  assertCaught(
    {
      'biorouter-self-test.yaml': (text) => text.replace(
        /forged_call_denial=NOT OBSERVABLE/g,
        'forged_call_denial=PASS'
      ),
    },
    'standalone-contract',
    /forged_call_denial=NOT OBSERVABLE/
  );
});

test('standalone-contract: the guide cannot omit the checker scope', () => {
  assertCaught(
    {
      'docs/crew/design/cli-guide.md': (text) => text.replace(
        /hidden_cli_no_invocation_v1/g, 'some_other_contract'
      ),
    },
    'standalone-contract',
    /native contract limits/
  );
});

test('standalone-contract: an input echo stays optional, exact and initial', () => {
  for (const path of ['biorouter-self-test.yaml', 'docs/crew/design/cli-guide.md']) {
    assertCaught(
      { [path]: (text) => text.replace('You may see no input echo.', 'You must see an input echo.') },
      'standalone-contract',
      /omits the input echo contract/
    );
    assertCaught(
      {
        [path]: (text) => text.replace(
          'Any input echo must be one exact initial user message.',
          'Input echoes may occur anywhere.'
        ),
      },
      'standalone-contract',
      /omits the input echo contract/
    );
    assertCaught(
      {
        [path]: (text) =>
          path === 'biorouter-self-test.yaml'
            ? text.replace('You may see no input echo.',
              'You may see no input echo. A missing input echo fails.')
            : text + '\nA missing input echo fails.\n',
      },
      'standalone-contract',
      /requires an input echo the native stream may omit/
    );
  }
});

test('standalone-contract: stdin submission does not prove model input delivery', () => {
  for (const path of ['biorouter-self-test.yaml', 'docs/crew/design/cli-guide.md']) {
    assertCaught(
      {
        [path]: (text) => text.replace(
          'The checker sends the exact prompt to stdin.',
          'The model confirms receipt of the exact prompt.'
        ),
      },
      'standalone-contract',
      /omits the input echo contract/
    );
    assertCaught(
      {
        [path]: (text) => text.replace(
          'You cannot prove which prompt the model received from stream output alone.',
          'You can prove which prompt the model received from stream output alone.'
        ),
      },
      'standalone-contract',
      /omits the input echo contract/
    );
  }
});

test('the tree as committed passes every rule', () => {
  assert.deepEqual(checkCrewManual(real), []);
});
