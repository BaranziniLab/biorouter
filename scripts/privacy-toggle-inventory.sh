#!/usr/bin/env bash
#
# Issue #56 Task 30, Step 5 — the structural half of the master toggle's gate.
#
# The BEHAVIOURAL gate is the matrix in `crates/biorouter/tests/privacy_toggle.rs`
# (plus its three siblings, listed in that file's header). This catches the two
# failures a matrix test cannot see: an enforcement point added later with no row,
# and a gate nobody wired at all.
#
#   ./scripts/privacy-toggle-inventory.sh          # verify against the pinned lists
#   ./scripts/privacy-toggle-inventory.sh --print  # print the observed lists
#
# ⚠ COMMITTED, and that is the point. Task 30 specified this gate as a block of
# shell in a plan document. It was run once, by hand, and two reviewers correctly
# observed that a mechanism which exists only in someone's terminal pins nothing.
# Running it from source also surfaced two defects in the plan's own text, both
# recorded below where they were fixed.

set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MODE="${1:-verify}"
rc=0
nfail=0
fail() { echo "FAIL  $*"; rc=1; nfail=$((nfail + 1)); }
ok() { echo "ok    $*"; }

# Checks (0) and (4) read the desktop UI's TypeScript through its syntax tree,
# with the desktop's own `typescript` (`npm ci` in `ui/desktop`). Without it they
# fail, never skip.
NODE="$ROOT/bin/node"; [ -x "$NODE" ] || NODE=node
work=$(mktemp -d "${TMPDIR:-/tmp}/privacy-toggle-inventory.XXXXXX")
trap 'rm -rf "$work"' EXIT

# ─────────────────────────────────────────────────────────────────────────────
# (0) The panel is MOUNTED. A settings screen that is written and never reached
#     is the failure this looks for: declared, plausible, zero consumers.
#
#     Settings is one page now, not four tabs, so the chain is checked instead:
#     `SettingsView` renders `AppSettingsSection`, which renders `PrivacyPanel`,
#     each exactly once and neither behind a condition, and the panel carries
#     the section id the `privacy` deep link in `settingsSections.ts` lands on.
#
#     ⚠ "Behind a condition" is read from the syntax tree (since 2026-12-16).
#     The element must sit in the return statement that ends its file's default
#     export function, with no `&&`, `||`, `??` or `? :` arm, no `if`, loop or
#     `switch` around it, no inner function between them, and no earlier
#     `return` in that function. The line check before it saw only the element's
#     own line and the one above, so moving the panel into the page's
#     `{desktop && (<SettingSection …>` block, which a `biorouter serve` page
#     never shows, passed it.
SETTINGS="ui/desktop/src/components/settings"
n0=$nfail
mount_js="$work/mounted.js"
cat > "$mount_js" <<'JS'
const fs = require('fs');
const path = require('path');
const [root, rel, el] = process.argv.slice(2);
let ts;
try {
  ts = require(path.join(root, 'ui/desktop/node_modules/typescript'));
} catch {
  console.log('the check cannot run: ui/desktop has no typescript (run npm ci there)');
  process.exit(2);
}
const file = path.join(root, rel);
const sf = ts.createSourceFile(file, fs.readFileSync(file, 'utf8'), ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
const K = ts.SyntaxKind;
const found = [];
(function visit(n) {
  if ((ts.isJsxSelfClosingElement(n) || ts.isJsxOpeningElement(n)) && n.tagName.getText(sf) === el) found.push(n);
  ts.forEachChild(n, visit);
})(sf);
if (found.length !== 1) {
  console.log(`should render <${el}> exactly once, found ${found.length}`);
  process.exit(1);
}
const isDefaultExport = (f) =>
  ts.isFunctionDeclaration(f) &&
  (f.modifiers || []).some((m) => m.kind === K.ExportKeyword) &&
  (f.modifiers || []).some((m) => m.kind === K.DefaultKeyword);
const hasReturn = (n) => {
  if (ts.isReturnStatement(n)) return true;
  if (ts.isFunctionLike(n)) return false;
  return ts.forEachChild(n, hasReturn) || false;
};
const why = [];
let child = ts.isJsxOpeningElement(found[0]) ? found[0].parent : found[0];
let ret = null;
let fn = null;
for (let cur = child.parent; cur && !ts.isSourceFile(cur); child = cur, cur = cur.parent) {
  if (ts.isFunctionLike(cur)) {
    fn = cur;
    break;
  }
  if (ts.isReturnStatement(cur)) ret = cur;
  const op = ts.isBinaryExpression(cur) && cur.right === child ? cur.operatorToken.kind : null;
  if (op === K.AmpersandAmpersandToken || op === K.BarBarToken || op === K.QuestionQuestionToken) {
    why.push(`the right of \`${cur.left.getText(sf)} ${cur.operatorToken.getText(sf)}\``);
  } else if (ts.isConditionalExpression(cur) && (cur.whenTrue === child || cur.whenFalse === child)) {
    why.push(`a branch of \`${cur.condition.getText(sf)} ? :\``);
  } else if (ts.isIfStatement(cur) || ts.isIterationStatement(cur, false) || ts.isSwitchStatement(cur) || ts.isTryStatement(cur)) {
    why.push(`inside ${K[cur.kind]}`);
  }
}
if (!fn || !isDefaultExport(fn)) why.push('not in the return of the file\'s `export default function`');
else if (!ret || ret.parent !== fn.body) why.push('not in a return statement directly in the function body');
else {
  for (const st of fn.body.statements) {
    if (st === ret) break;
    if (hasReturn(st)) {
      const line = sf.getLineAndCharacterOfPosition(st.getStart(sf)).line + 1;
      why.push(`after an earlier return (line ${line})`);
      break;
    }
  }
}
if (why.length) {
  const line = sf.getLineAndCharacterOfPosition(found[0].getStart(sf)).line + 1;
  console.log(`renders <${el}> behind a condition (line ${line}): ${why.join('; ')}`);
  process.exit(1);
}
JS
mounted() { # <file> <element> <module it is imported from>
  local file="$ROOT/$1" el="$2" from="$3" why
  grep -qE "^import $el from '$from';" "$file" \
    || { fail "$1 does not import $el from '$from'"; return; }
  why=$("$NODE" "$mount_js" "$ROOT" "$1" "$el" 2>&1) || fail "$1 ${why:-could not be read}"
}
mounted "$SETTINGS/SettingsView.tsx" AppSettingsSection './app/AppSettingsSection'
mounted "$SETTINGS/app/AppSettingsSection.tsx" PrivacyPanel '../privacy/PrivacyPanel'
grep -q 'id={SETTINGS_SECTION_IDS.privacy}' "$ROOT/$SETTINGS/privacy/PrivacyPanel.tsx" \
  || fail "PrivacyPanel does not carry the section id the privacy deep link lands on"
grep -qE "privacy: \{ tab: '[a-z]+', sectionId: SETTINGS_SECTIONS\.privacy\.id \}" \
  "$ROOT/$SETTINGS/settingsSections.ts" \
  || fail "the privacy deep link does not land on the Privacy section"
[ "$nfail" -eq "$n0" ] && ok "Settings renders the Privacy panel, unconditionally, where the privacy link lands"

# ─────────────────────────────────────────────────────────────────────────────
# (1) The toggle is never read through `Config::get_param`, whose middle branch
#     resolves an environment variable that an agent holding `developer__shell`
#     can set. The reader is the config LOADER, so this is asserted on the loader
#     and on what it calls, and on the predicate.
# ─────────────────────────────────────────────────────────────────────────────
# The loader takes its answer from `master_switch::load`, which reads the
# switch's own record beside `config.yaml` (DR-22), not a configuration key. The
# one read of `config.yaml` left is `migrate_once`, which carries a retired key
# into the record once. So the rule is asserted where the reads now are: none of
# these reaches `get_param` or the environment, and the migration reads the
# loaded values map exactly once. Line comments are dropped before counting,
# because `migrate_once` explains in one why it does not call `get_param`.
n0=$nfail
code() { sed -E 's#//.*$##'; }
loader() { awk '/fn load_privacy_tiers_from_config/,/^}/' "$ROOT/crates/biorouter/src/privacy/mod.rs"; }
switch_fn() {
  awk -v H="^pub fn $1[(]" '$0 ~ H { p = 1 } p { print } p && /^}/ { exit }' \
    "$ROOT/crates/biorouter/src/privacy/master_switch.rs"
}
[ "$(loader | code | grep -c 'get_param')" -eq 0 ] \
  || fail "the loader reads the toggle through Config::get_param"
[ "$(loader | code | grep -c 'master_switch::load(')" -eq 1 ] \
  || fail "the loader must take its answer from master_switch::load exactly once"
for f in load migrate_once read_record_in; do
  body=$(switch_fn "$f" | code)
  if [ -z "$body" ]; then
    fail "master_switch::$f was not found"
  elif printf '%s\n' "$body" | grep -q 'get_param\|env::'; then
    fail "master_switch::$f reads through Config::get_param or the environment"
  fi
done
[ "$(switch_fn migrate_once | code | grep -c 'all_values()')" -eq 1 ] \
  || fail "the one-time migration must read all_values() exactly once"
[ "$(awk '/fn privacy_tiers_enabled/,/^}/' "$ROOT/crates/biorouter-mcp/src/privacy_toggle.rs" \
     | grep -c 'get_param\|env')" -eq 0 ] \
  || fail "the storage crate must know nothing about config"
[ "$nfail" -eq "$n0" ] && ok "the loader and the predicate read the switch's record, never get_param or the environment"

# ─────────────────────────────────────────────────────────────────────────────
# The scan. Enumerates `(file, enclosing fn)` pairs for a pattern, which is what
# makes this stronger than a per-file count: three calls in one file is
# satisfiable by three calls in ONE function.
#
# ⚠ Three details, every one found by RUNNING this and not by reading it.
#
# (a) The patterns escape `(` as `[(]`, never `\(`: a dynamic regex reaches awk
#     as a STRING, and BSD awk rejects `\(` with "illegal primary in regular
#     expression" — on every file, so the whole scan produces nothing and every
#     check passes vacuously.
#
# (b) `#[cfg(test)] mod` blocks are skipped, or Task 12's own tests fail this:
#     they construct `PrivacyRefusal` and quite rightly do not read the toggle.
#     The skip triggers on `#[cfg(test)]` FOLLOWED BY a `mod` line, not on the
#     attribute alone — `update_provider` carries a `#[cfg(test)]` on a
#     statement, and stopping there would blind the rest of `agent.rs`.
#
# (c) **That skip has to END.** The plan's version set the flag and never
#     cleared it, so a file was invisible from its FIRST `#[cfg(test)] mod`
#     onward. `agents/agent.rs` has a nested one at line 422 and its four toggle
#     reads at 3323, 3545, 4753 and 7377 — Gate B's turn barrier, Gate B'`s
#     assertion in `provider()`, DR-4's ratchet and the cached-classification
#     skip. All four were invisible to the gate that exists to find them, which
#     is precisely the "wired to some of the gates" failure Step 5 was written
#     to reject, one level up. A column-0 `}` closes the enclosing top-level
#     item, so it is where the skip ends: rustfmt indents everything inside a
#     `mod`, so the only unindented `}` in a test module is its own last line.
#
# (d) **A `mod foo;` DECLARATION has no body to skip**, and treating it as one is
#     the same defect as (c) wearing a different hat. `crates/biorouter/src/
#     privacy/mod.rs` declares `#[cfg(test)] mod disclosure_tests;` in its module
#     list, thirty lines above `load_privacy_tiers_from_config` — so the skip
#     swallowed the loader and this script reported ONE writer of the toggle
#     where the tree has two, i.e. it lost sight of the startup load, which is
#     the more important of the two. `providers/mod.rs` has had the identical
#     shape (`#[cfg(test)] mod tier_tests;`) since Task 5 and was blinding
#     everything below it silently, because that file happens to hold nothing
#     this scan looks for. The external file is scanned in its own right, so
#     nothing is lost by not skipping the declaration; what the skip is FOR is an
#     inline `mod tests { … }`, and those do not end in a semicolon.
#
# (e) **The skip has to DISARM as well as end**, which is (c) once more at one
#     line's remove. The declaration branch consumed the `mod …;` line and left
#     `pending` set, so the NEXT `mod` line — an ordinary, inline, non-test one —
#     was skipped as though the attribute had been on it, taking everything
#     inside it with it. `privacy/mod.rs` and `providers/mod.rs` both happen to
#     follow their declaration lists with something other than a `mod` line, so
#     the tree does not reach it today; that is luck, not a property. The same
#     armed-forever shape is why a `#[cfg(test)] mod x;` written on ONE line no
#     longer arms the skip at all: it has no body, and the `mod` after it is not
#     its business.
#
# (f) **A test FILE is skipped whole**, by the rule the wiring census uses
#     (`is_production_file` in `crates/biorouter/tests/privacy_guard_wiring.rs`):
#     `tests.rs`, `*_test.rs`, `*_tests.rs`, `tests_*.rs` and anything under a
#     `tests/` folder. Such a file is a `#[cfg(test)] mod x;` declared elsewhere,
#     so (d) scans it in its own right, and nothing inside it says it is a test.
#     Without this, a test that flips the toggle to check a gate
#     (`session_manager_required_affiliation_tests.rs`) counted as a third and
#     fourth writer, and a test NAMED for the opt out counted as a second
#     predicate.
#
# (g) **A comment line is not code.** A `//` or `///` line is skipped before it
#     can match. A doc comment sits ABOVE its `fn` line, so the scan filed it
#     under the function before it: `decision/service.rs::advice_text` was
#     "reading" the toggle through the next function's doc, and
#     `agent_drafter/catalog.rs::discover_kbs` held a list A row on a comment
#     explaining that it had STOPPED reading the toggle (Finding 17). A skipped
#     comment line also keeps `pending` armed, so a comment between
#     `#[cfg(test)]` and its `mod` no longer disarms the test skip.
# ─────────────────────────────────────────────────────────────────────────────
TEST_FILES='/src/(.*/)?tests/|/(tests|tests_[^/]*|[^/]*_tests?)\.rs$'
SCAN_AWK='
      intest && /^\}/ { intest = 0; next }
      intest { next }
      /^[[:space:]]*\/\// { next }
      pending && /^[[:space:]]*(pub[^ ]*[[:space:]]+)?mod[[:space:]]/ {
        if ($0 !~ /;[[:space:]]*$/) intest = 1
        pending = 0
        next
      }
      { pending = ($0 ~ /^[[:space:]]*#\[cfg\(test\)\]/ && $0 !~ /;[[:space:]]*$/) }
      /^[[:space:]]*(pub([(][a-z()]+[)])?[[:space:]]+)?(async[[:space:]]+)?fn[[:space:]]+[A-Za-z_]/ {
        match($0, /fn[[:space:]]+[A-Za-z_][A-Za-z0-9_]*/)
        cur = substr($0, RSTART, RLENGTH); sub(/^fn[[:space:]]+/, "", cur)
      }
      $0 ~ RE && LINES { print F ":" FNR ":" $0; next }
      $0 ~ RE && cur != "" { print F "\t" cur }
'
# `scan_lines` is the same walk over every `.rs` under `crates/`, printing each
# matching line, including one that sits before any `fn`.
scan_lines() {
  grep -rlE "$1" --include='*.rs' "$ROOT"/crates/ 2>/dev/null \
    | grep -vE "$TEST_FILES|^$ROOT/crates/[^/]+/tests/" | while read -r f; do
    awk -v F="${f#"$ROOT"/}" -v RE="$1" -v LINES=1 "$SCAN_AWK" "$f"
  done
}
scan() {
  grep -rlE "$1" --include='*.rs' "$ROOT"/crates/*/src/ 2>/dev/null \
    | grep -vE "$TEST_FILES" | while read -r f; do
    awk -v F="${f#"$ROOT"/}" -v RE="$1" -v LINES=0 "$SCAN_AWK" "$f"
  done | sort -u
}
# ─────────────────────────────────────────────────────────────────────────────
# (2) There is exactly ONE predicate and exactly TWO writers, the startup load
#     and `master_switch::apply`. A second, narrower flag is how a scoped
#     opt-out comes back through the side door, and it would pass the
#     behavioural matrix as long as the master one is wired everywhere the
#     matrix looks.
#
#     ⚠ Through `scan`, not a bare grep. The plan's text greps `crates/*/src/`
#     and expects 2; the storage module's own `the_setter_round_trips` test
#     names the setter three more times from inside a `#[cfg(test)] mod`, so a
#     bare grep reports 5 and "expect: exactly 2" reads as a failure that is
#     not one. The plan's own note concedes the scan "excludes `#[cfg(test)]`
#     -gated helpers only if this lives in a test module" — it does; the counter
#     just has to know that too.
#
#     The predicate search covers every `.rs` under `crates/` as it always did,
#     minus test code by (b) and (f): an integration test or a test module NAMED
#     for the opt out (`…_still_obeys_the_privacy_opt_out`) is not a predicate.
# ─────────────────────────────────────────────────────────────────────────────
second_predicate=$(scan_lines 'fn privacy_.*_enabled|PRIVACY_.*ENFORCEMENT|privacy_opt_out' \
  | grep -v "fn privacy_tiers_enabled" | grep -v "privacy_tiers_enabled()")
if [ -z "$second_predicate" ]; then
  ok "one predicate: privacy_tiers_enabled"
else
  fail "a second privacy predicate exists:
$second_predicate"
fi

writers=$(scan 'set_privacy_tiers_enabled[(]' | grep -v 'privacy_toggle\.rs')
writer_n=$(printf '%s\n' "$writers" | grep -c . )
if [ "$writer_n" -eq 2 ]; then
  ok "exactly two writers: the startup load and master_switch::apply, the body of /config/upsert's gated arm"
else
  fail "expected 2 writers of the toggle, found $writer_n:
$writers"
fi

# ─────────────────────────────────────────────────────────────────────────────
# (3a) THE INVENTORY, split across the TWO axes the toggle can travel on.
#
# ⚠ WHY TWO LISTS. `CallCapability::sample` reads the provider tier and the
#   master toggle together, at one instant, and threads the pair. So an
#   enforcement point on a TOOL-CALL path must NOT read the toggle again — a
#   second read is the defect that lets a call pass Gate C with tiers on and
#   then relax a later barrier with tiers off. Those ask `cap.enforced()` /
#   `cap.restricts_private_data()` instead, and are list B.
#
#   The gates that are NOT on a tool-call path have no `CallCapability` to
#   consult — a provider bind, a turn, a spawn, a search, an HTTP route — and
#   each reads the toggle itself. Those are list A.
#
#   A gate that demands a direct toggle read everywhere would FAIL the design
#   this feature actually has, and the pressure it applies is toward re-adding
#   the second read. That is worse than no gate.
#
# ⚠ `privacy/visibility.rs::visible_to` is on NEITHER list. It is a PURE
#   predicate over (caller tier, target classification); the toggle is folded in
#   at each caller through `cap.enforced()`. Left reading the toggle it would be
#   a second read on `chatrecall`'s path. Its row in the behavioural matrix
#   stays — asserted through a caller, which is row 7.
# ─────────────────────────────────────────────────────────────────────────────
# Every row below was read at its call site when the lists were regenerated
# (2026-12-16). A row's group says why it reads the switch directly. Most are
# off the tool-call path. Nine are reached from a tool call; each of those cites
# the comment in the code that records the decision to read directly there
# (`want_a_reached_from_a_tool`). A direct read reached from a tool call that no
# comment decides on is not a row: the check fails on it (see the note there).
want_a() { cat <<'ROWS'
crates/biorouter-server/src/routes/agent.rs	agent_add_extension
crates/biorouter-server/src/routes/agent.rs	bind_chat_provider
crates/biorouter-server/src/routes/agent.rs	of
crates/biorouter-server/src/routes/agent.rs	prepare_new_session_provider
crates/biorouter-server/src/routes/agent.rs	seeded_tier_effect
crates/biorouter-server/src/routes/agent.rs	start_new_chat
crates/biorouter-server/src/routes/apps.rs	bind_app_provider
crates/biorouter-server/src/routes/config_management.rs	set_config_provider
crates/biorouter-server/src/routes/decisions.rs	decide
crates/biorouter-server/src/routes/decisions.rs	delete_phase_gate
crates/biorouter-server/src/routes/decisions.rs	list_decision_models
crates/biorouter-server/src/routes/decisions.rs	put_decision_chat
crates/biorouter-server/src/routes/decisions.rs	put_decision_settings
crates/biorouter-server/src/routes/decisions.rs	put_phase_gate
crates/biorouter-server/src/routes/dictation.rs	admit_stream_target
crates/biorouter-server/src/routes/dictation.rs	stream_dictionary
crates/biorouter-server/src/routes/dictionary.rs	post_dictionary_observations
crates/biorouter-server/src/routes/session.rs	attach_public_because
crates/biorouter-server/src/routes/session.rs	bound_model_tier_for_basis
crates/biorouter-server/src/routes/session_reach.rs	http_caller
crates/biorouter-server/src/routes/session_reach.rs	schedule_reach
crates/biorouter-server/src/routes/session_reach.rs	session_reach
crates/biorouter-server/src/routes/session_reach.rs	work_reach
crates/biorouter/src/agents/subagent_tool.rs	check_child_monitors
crates/biorouter/src/agents/subagent_tool.rs	create_subagent_session_under
crates/biorouter/src/agents/subagent_tool.rs	resolve_child_privacy
crates/biorouter/src/privacy/alt_provider.rs	assert_alt_provider_allowed
crates/biorouter/src/privacy/capability.rs	sample
crates/biorouter/src/scheduler.rs	execute_job
crates/biorouter/src/session/session_manager.rs	authorize_export
crates/biorouter/src/session/session_manager.rs	bind_provider_if_allowed
crates/biorouter/src/session/session_manager.rs	write_public_basis
crates/biorouter/src/settings/write_gate.rs	config_guard_refusal
crates/biorouter/src/workflow/privacy.rs	assert_workflow_provider_allowed
ROWS
}
# Why the rows added on 2026-12-16 belong, one line each:
#   routes/agent.rs of: `RestoreStanding::of`, the restore bind's standing (DR-16),
#     used by restart, `update_working_dir` and a turn injected into a cold chat.
#   routes/agent.rs prepare_new_session_provider, start_new_chat, seeded_tier_effect:
#     the new-chat bind (SD-12) and the decision settings a new chat starts with.
#   routes/apps.rs bind_app_provider: an application session's model bind (DR-21).
#   routes/decisions.rs (six): each decision route samples once per request.
#   routes/dictation.rs, routes/dictionary.rs: the dictionary's tier rule at its
#     HTTP doors (`bias_set` gets the value).
#   routes/session.rs attach_public_because, bound_model_tier_for_basis: the
#     sidebar's and `GET /sessions/{id}`'s note that a decision model made a chat
#     public (DR-33). Text only: the doc of `privacy_basis` says no gate reads it.
#   routes/session_reach.rs http_caller, session_reach, work_reach, schedule_reach:
#     the one reach decision every HTTP route that names a chat asks.
#   subagent_tool.rs resolve_child_privacy: a spawn's one read, carried in
#     `ParentSample.privacy_enforced` to `judge_child` and
#     `filter_child_extensions` (it replaced `apply_settings_overrides`'s read).
#   subagent_tool.rs create_subagent_session_under, check_child_monitors: the
#     spawn's stranded-copy refusal and a child's monitors, at spawn.
#   scheduler.rs execute_job: a scheduled run's model refusal (`scheduled_run_refusal`).
#   session_manager.rs authorize_export, write_public_basis: the CLI's session
#     export, and DR-33's basis, written by the decision routes, the CLI and a
#     workflow's seed.
#   workflow/privacy.rs assert_workflow_provider_allowed: a workflow's model bind.

# HTTP routes and the CLI's doors that report or decide on the switch.
#   config_management.rs privacy_tiers_wire_value, privacy_tiers_record_wire_value
#     and settings/records.rs read REPORT the live value (GET /config, the
#     settings record); they refuse nothing.
#   The CLI rows are commands, never tool calls: each passes the value to the
#     local store's reach check, the dictionary's `bias_set`, or a start or turn
#     gate (`web.rs` says it: "a turn is not a tool call").
want_a_doors() { cat <<'ROWS'
crates/biorouter-cli/src/commands/decide.rs	chat_and_model
crates/biorouter-cli/src/commands/dictate.rs	prepare_dictionary
crates/biorouter-cli/src/commands/session_decisions.rs	handle_session_decisions
crates/biorouter-cli/src/commands/session_gates.rs	local_store
crates/biorouter-cli/src/commands/session_monitors.rs	local_store
crates/biorouter-cli/src/commands/session_subagents.rs	from_local_store
crates/biorouter-cli/src/commands/transcribe.rs	prepare_dictionary
crates/biorouter-cli/src/commands/web.rs	turn_reach
crates/biorouter-cli/src/dictation/frontend.rs	dictionary
crates/biorouter-cli/src/dictation/frontend.rs	observe_correction
crates/biorouter-cli/src/session/builder.rs	apply_start_decisions
crates/biorouter-cli/src/session/builder.rs	build_session
crates/biorouter-cli/src/session/builder.rs	privacy_start_refusal
crates/biorouter-cli/src/session/tui/mod.rs	refresh_context
crates/biorouter-server/src/routes/config_management.rs	privacy_tiers_record_wire_value
crates/biorouter-server/src/routes/config_management.rs	privacy_tiers_wire_value
crates/biorouter/src/settings/records.rs	read
ROWS
}
# Reached from a tool call, read directly on purpose. NOT a pattern to copy.
# Each row cites the comment that records the decision to read directly there:
#   bug_report/mod.rs handle_report_bug: `platform__report_bug`. The module doc
#     says "The switch is read once, in [`handle_report_bug`], and threaded", and
#     the read carries "read ONCE and threaded: both halves act on it". No decision
#     on that call uses a `CallCapability`: the agent loop's branch in
#     `dispatch_tool_call_after_sidecar` runs with none (a platform tool never runs
#     in the background, and the branch returns before the loop samples one), and
#     the bridge's `ChatBridgeDispatch::dispatch` drops the grant's on purpose
#     (`dispatch_report_bug`'s doc: "It takes no `CallCapability`").
#   knowledge/server.rs kb_export, knowledge/tier.rs assert_reachable,
#     ratchets_are_live: the knowledge tools' choke points. `biorouter-mcp` cannot
#     see a `CallCapability` (the comments at `kb_export` and `assert_reachable`
#     say so), and `knowledge_tool.rs` `kb_caller` passes only the tier so that
#     the barrier's read is the one read. `ratchets_are_live` is the one read that
#     `raise_unlocked`, `add_owners_unlocked` and the merge's dry run ask.
#   chat_history_search.rs filters_private_sessions, filters_by_affiliation:
#     Gate D's SQL predicates, also served to the HTTP search route and the CLI.
#     On `chatrecall`'s SEARCH arm, `filters_private_sessions`'s doc argues the
#     tier collapse makes its read moot there, and the arm's own comment says
#     the affiliation clause "reads the toggle itself" so the rule holds for
#     any caller.
#   alt_provider.rs assert_alt_provider_matches_session: a second read on
#     `platform__ingest_source`'s path, measured and bounded in its own comment
#     ("a departure from the house rule — measured, bounded and recorded").
#   extension_manager.rs cross_affiliation_preview: `models__change`'s
#     `switch_chat` card. Its doc says "The master switch is read once here: a
#     card is not a tool-call path": the model it previews is not bound, so no
#     capability was sampled for it, and the bind after Allow asks again (Gate A).
#   session_reach.rs settings_caller: a chat's settings tool reaches the dictionary
#     and dictation history doors through `SettingsHost`, which carries no
#     capability, so the chat is judged as a secret-only HTTP caller stating Public.
# ⚠ NOT rows, though the scan reports them (measured 2026-12-16). Each is a direct
#   read on a path that samples a `CallCapability`, and no comment decides on
#   reading directly there, so this check fails on them until the code changes:
#   `session_manager.rs record_session_affiliation`: AR-7's affiliation record. Its
#     one production caller, `ratchet_for_private_extension`, runs only when the
#     dispatch's admitted `cap.enforced()` said yes (`dispatch_resolved_tool_call`),
#     then the record reads the switch again. A flip between them ratchets the tier
#     and records no institution.
#   `conversation_ingest.rs readable` and `ingest_conversation_with_curation_profile`:
#     Gate G's tier half and affiliation half, each read once per selected chat.
#     `readable`'s comment says "an ingest is not a tool dispatch", but
#     `platform__ingest_conversation` is one: `handle_ingest_conversation` samples
#     a `CallCapability` and decides the knowledge base's reach with it.
want_a_reached_from_a_tool() { cat <<'ROWS'
crates/biorouter-mcp/src/knowledge/server.rs	kb_export
crates/biorouter-mcp/src/knowledge/tier.rs	assert_reachable
crates/biorouter-mcp/src/knowledge/tier.rs	ratchets_are_live
crates/biorouter-server/src/routes/session_reach.rs	settings_caller
crates/biorouter/src/agents/bug_report/mod.rs	handle_report_bug
crates/biorouter/src/agents/extension_manager.rs	cross_affiliation_preview
crates/biorouter/src/privacy/alt_provider.rs	assert_alt_provider_matches_session
crates/biorouter/src/session/chat_history_search.rs	filters_by_affiliation
crates/biorouter/src/session/chat_history_search.rs	filters_private_sessions
ROWS
}
# `agent.rs`'s rows, in their own block because they are the ones the plan's
# scan could not see at all (see the scan's note (c)): Gate B's turn barrier and
# DR-4's ratchet in `reply_with_computer_use_scope` (it was `reply`, which now
# calls it), Gate B''s assertion in `provider`, the cached-classification skip in
# `update_provider`, the eager-compaction skip, the bound provider's decision
# axes (`install_bound_provider`, DR-33), a decision chat's turn
# (`reply_decision_chat`) and the monitor points in the reply loop
# (`check_monitor_point`), none of which is a tool dispatch.
want_a_extra() { cat <<'ROWS'
crates/biorouter/src/agents/agent.rs	check_monitor_point
crates/biorouter/src/agents/agent.rs	install_bound_provider
crates/biorouter/src/agents/agent.rs	maybe_spawn_eager_compaction
crates/biorouter/src/agents/agent.rs	provider
crates/biorouter/src/agents/agent.rs	reply_decision_chat
crates/biorouter/src/agents/agent.rs	reply_with_computer_use_scope
crates/biorouter/src/agents/agent.rs	update_provider
ROWS
}
# Rows removed on 2026-12-16, each because the read moved, not because a gate
# went away: `agent_drafter/catalog.rs discover_kbs` asks `caller.can_reach`,
# which reaches `assert_reachable` (its old match was a comment);
# `tier.rs raise_unlocked` asks `ratchets_are_live`; `agent.rs reply` calls
# `reply_with_computer_use_scope`; `subagent_tool.rs apply_settings_overrides`
# returns `resolve_child_privacy`'s answer.
#
# ⚠ `extension_manager.rs::get_extensions_info` is NOT a row, and the plan's
#   list B had it. It reads `extensions_prompt_view(None)`, which filters by
#   `extension_reach`, a list B row, so it holds no capability of its own and
#   asks for none. Adding it would demand a second read on a path that already
#   has one answer. Gates E and F2 are asserted behaviourally through it all the
#   same (matrix row 4/5), which is the difference between what this inventory
#   pins and what the matrix pins.
#
# List B: every row calls `.enforced()` or `.restricts_private_data()`, which only
# `CallCapability` defines (`privacy/capability.rs`), on the capability the call
# was admitted with. Rows removed on 2026-12-16 moved into a helper that is now
# the row: `allowed_extension_keys` and `extensions_prompt_view` ask
# `extension_reach`; `assert_extension_reachable` asks `reachability_refusal`;
# `dispatch_tool_call` asks `dispatch_resolved_tool_call` and
# `authorize_dispatch_boundaries`; `check_enable_allowed` asks
# `extension_manager_enable_refusal`, whose body is `extension_enable_refusal_inner`.
want_b() { cat <<'ROWS'
crates/biorouter-server/src/routes/crew_tools/mod.rs	lists_chat
crates/biorouter-server/src/routes/crew_tools/mod.rs	origin_admits
crates/biorouter-server/src/routes/crew_tools/mod.rs	release
crates/biorouter-server/src/routes/crew_tools/tasks.rs	output_allowed
crates/biorouter-server/src/routes/crew_tools/workspace.rs	grants_list
crates/biorouter/src/agents/agent.rs	waits_for_next_turn
crates/biorouter/src/agents/background_tool_job.rs	admissible_chat
crates/biorouter/src/agents/background_tool_job.rs	allows
crates/biorouter/src/agents/background_tool_job.rs	from_admission
crates/biorouter/src/agents/chatrecall_extension.rs	handle_chatrecall
crates/biorouter/src/agents/chatrecall_extension.rs	ratchet_reader
crates/biorouter/src/agents/decisions_extension.rs	call_tool
crates/biorouter/src/agents/dictionary_extension.rs	ratchet_reader
crates/biorouter/src/agents/extension_manager.rs	authorize_dispatch_boundaries
crates/biorouter/src/agents/extension_manager.rs	dispatch_resolved_tool_call
crates/biorouter/src/agents/extension_manager.rs	extension_listing_lines
crates/biorouter/src/agents/extension_manager.rs	extension_reach
crates/biorouter/src/agents/extension_manager.rs	for_call
crates/biorouter/src/agents/extension_manager.rs	reachability_refusal
crates/biorouter/src/agents/recurring.rs	private_reach_of_this_chat
crates/biorouter/src/agents/recurring.rs	schedule_management
crates/biorouter/src/agents/recurring.rs	schedule_sessions
crates/biorouter/src/agents/recurring.rs	slash_verb_reaches
crates/biorouter/src/agents/schedule_tool.rs	handle_create_job
crates/biorouter/src/agents/schedule_tool.rs	handle_list_sessions
crates/biorouter/src/agents/workspace_extension.rs	complete_phase
crates/biorouter/src/agents/workspace_extension.rs	declare_plan
crates/biorouter/src/agents/workspace_extension.rs	handle_monitor
crates/biorouter/src/agents/workspace_extension.rs	list_workspace_page
crates/biorouter/src/agents/workspace_extension.rs	record_new_session_crossing
crates/biorouter/src/agents/workspace_extension.rs	refuse_unless_direct_subagent_child_for
crates/biorouter/src/agents/workspace_extension.rs	refuse_unless_writable
crates/biorouter/src/agents/workspace_inspector.rs	inspect_with_pinned_capability
crates/biorouter/src/agents/workspace_inspector.rs	uninspected_crossing_refusal
crates/biorouter/src/dictation/history.rs	agent_reads_dictation
crates/biorouter/src/model_setup/tool_host.rs	detail_standing
crates/biorouter/src/privacy/refusal.rs	extension_enable_refusal_inner
crates/biorouter/src/privacy/visibility.rs	refuse_unless_readable
ROWS
}

have_a=$(scan 'privacy_tiers_enabled[(][)]' | grep -v '/privacy/mod\.rs' | grep -v '/privacy_toggle\.rs')
have_b=$(scan '[.](enforced|restricts_private_data)[(][)]' | grep -v '/privacy/capability\.rs')

if [ "$MODE" = "--print" ]; then
  echo "== list A (direct toggle reads) =="; echo "$have_a"
  echo "== list B (capability consumers, on the tool-call path) =="; echo "$have_b"
  exit 0
fi

want_a_all=$( { want_a; want_a_doors; want_a_reached_from_a_tool; want_a_extra; } | sort -u )
if diff -u <(echo "$want_a_all") <(echo "$have_a"); then
  ok "exactly the listed gates read the toggle directly, and nothing else does"
else
  fail "the toggle's call sites and list A disagree.
      A '-' line is a list-A row whose gate does NOT read the toggle: that gate
      stays armed when the user turns the feature off. A '+' line is EITHER a new
      off-path enforcement point with no row, OR — far more likely, and the reason
      this split exists — a SECOND read of the toggle on a tool-call path, which
      reintroduces the sample-twice race. Add a row, or delete the read. Do not
      delete the '+' line from this list to make it pass."
fi
if diff -u <(want_b | sort -u) <(echo "$have_b"); then
  ok "every on-path gate decides from the capability it was handed"
else
  fail "the capability consumers and list B disagree. A '-' row is an on-path gate
      that decides some other way — check it is not re-reading a tier."
fi

# ─────────────────────────────────────────────────────────────────────────────
# (3b) THE CLOSURE THAT CATCHES A GATE NOBODY WIRED AT ALL. (3a) can only see a
#      gate that already reads the toggle. This starts from the other end: every
#      place that REFUSES on privacy grounds must sit inside a function that
#      reads the toggle or holds a capability. A new gate is, by definition, a
#      new refusal.
#
# ⚠ `tier::assert_reachable[(]` is NOT in this pattern, and the plan's text had
#   it. `assert_reachable` is itself a list-A row — it reads the toggle — so its
#   six CALL SITES (the three knowledge macros, `assert_kb_reachable`,
#   `stage_full_payload`, `assert_macro_target_reachable`, `handle_kb_frame`) are
#   governed transitively, and requiring them to read the toggle AGAIN is exactly
#   the double-read this feature's design forbids. With the pattern in, the gate
#   failed a correct tree with six false positives — the "gate that rejects the
#   correct implementation" failure class Task 30's own preamble is about.
# ─────────────────────────────────────────────────────────────────────────────
REFUSE='PrivacyRefusal::|privacy::refusal::|refusal::privacy_refusal[(]|path_policy::refusal[(]|PrivatePathPolicy::|privacy::visibility::'

# Sites that NAME a refusal without making one: they classify, word, import or
# carry a refusal another row made. Each is checked to still match, so a stale
# exemption is itself a failure rather than a silent widening. One line each,
# below the list, says what the matched line is.
exempt() { cat <<'ROWS'
crates/biorouter-cli/src/session/mod.rs	is_privacy_turn_refusal
crates/biorouter-server/src/routes/agent.rs	add_extension_tier_refusal
crates/biorouter-server/src/routes/agent.rs	bind
crates/biorouter-server/src/routes/agent.rs	into_response
crates/biorouter-server/src/routes/agent.rs	refusal
crates/biorouter-server/src/routes/agent.rs	restore_error
crates/biorouter-server/src/routes/apps.rs	capability_report
crates/biorouter-server/src/routes/apps.rs	configure_main_provider
crates/biorouter-server/src/routes/apps.rs	configure_worker_provider
crates/biorouter-server/src/routes/apps.rs	restore_route_provider
crates/biorouter/src/agents/agent.rs	restore_persisted_provider_if_missing
crates/biorouter/src/agents/bug_report/evidence.rs	looks_deliberate
crates/biorouter/src/agents/default_worker.rs	fallback_reason
crates/biorouter/src/agents/extension_manager.rs	explain_kb_refusal
crates/biorouter/src/agents/extension_manager.rs	extensions_prompt_view
crates/biorouter/src/agents/subagent_tool.rs	dropped_extension_note
crates/biorouter/src/agents/subagent_tool.rs	dropped_note
crates/biorouter/src/scheduler.rs	classify_scheduled_run
ROWS
}
# is_privacy_turn_refusal, looks_deliberate, classify_scheduled_run:
#     test a message for `TURN_REFUSAL_MARKER` (and the
#     shared opening), to recognise a refusal Gate B made.
# add_extension_tier_refusal: words the refusal `agent_add_extension` (list A)
#     decided under its one `enforced` read.
# bind, refusal: `RestoreStanding`'s accessor and sentence for the
#     verdict `RestoreStanding::of` (list A) decided.
# into_response: the scan's attribution of `RestoreStanding`'s
#     `bind: DefaultBind` field, a type, to the function above it.
# restore_error, restore_route_provider, fallback_reason:
#     `downcast_ref::<PrivacyRefusal>()` on an error a gate
#     already produced. They CLASSIFY a refusal; they do not
#     make one.
# capability_report: the scan's attribution of the `use ... PrivacyRefusal`
#     at the top of `mod app_provider_bind`, whose
#     `bind_app_provider` is list A.
# configure_main_provider, configure_worker_provider:
#     a `PrivacyRefusal` in the return type and a logging
#     closure: they hand up what `bind_app_provider` refused.
# restore_persisted_provider_if_missing:
#     passes `DefaultBind::PublicOnly` only for a row that
#     records a provider, where `default_bind_refused` is false.
# explain_kb_refusal: rewords a knowledge refusal `assert_reachable` (list A) made.
# extensions_prompt_view: words the note on extensions `extension_reach`
#     (list B) withheld.
# dropped_extension_note, dropped_note:
#     word the note on extensions a child was not given.
#     The decision is `filter_child_extensions`', on the
#     flag `resolve_child_privacy` (list A) sampled.

# Sites that refuse, but on a decision a list A or list B row made: they call
# that row, or are handed its answer. Requiring them to read the toggle again is
# the double read this design forbids (the same reason `tier::assert_reachable[(]`
# is kept out of the pattern above).
exempt_governed() { cat <<'ROWS'
crates/biorouter-server/src/routes/agent.rs	refuse_before_restoring
crates/biorouter/src/agents/agent.rs	restore_provider_from_session
crates/biorouter/src/agents/code_execution_extension/watch/durable.rs	open_cold_watch_supplier
crates/biorouter/src/agents/extension_manager.rs	cross_affiliation_denial
crates/biorouter/src/agents/extension_manager_extension.rs	check_enable_allowed_impl
crates/biorouter/src/agents/extension_manager_extension.rs	handle_install_extension
crates/biorouter/src/agents/extension_manager_extension.rs	validated_extension_removal
crates/biorouter/src/agents/schedule_tool.rs	handle_session_content
crates/biorouter/src/agents/subagent_tool.rs	filter_child_extensions
crates/biorouter/src/agents/subagent_tool.rs	judge_child
crates/biorouter/src/agents/subagent_tool.rs	resolve_child_extension_changes
crates/biorouter/src/agents/workspace_extension.rs	preflight_set_tools
crates/biorouter/src/agents/workspace_extension.rs	record_crossing_if_disclosed
crates/biorouter/src/agents/workspace_extension.rs	refuse_gated_extension_enable
crates/biorouter/src/agents/workspace_extension.rs	refuse_unless_visible
ROWS
}
# refuse_before_restoring, restore_provider_from_session:
#     refuse on the `DefaultBind` `RestoreStanding::of`
#     (list A) decided; with tiers off it is `MayRaise`.
#     The one other caller passes `PublicOnly` for a row
#     that records a provider, which never refuses.
# open_cold_watch_supplier, handle_install_extension, resolve_child_extension_changes,
# refuse_gated_extension_enable:
#     `extension_enable_refusal(cap, …)`, whose body is
#     `extension_enable_refusal_inner` (list B).
# check_enable_allowed_impl, validated_extension_removal:
#     `extension_manager_enable_refusal(cap, …)`, the same
#     body. ⚠ Its tier arm holds even with tiers off, on
#     purpose: "Public models may never spawn private
#     extensions through it" (its doc in refusal.rs).
# cross_affiliation_denial: refuses only when `cap.cross_affiliation_warning`
#     answers, which is never unless the sampled
#     `enforced` is true (`affiliation::gate_cross_affiliation`).
# handle_session_content, refuse_unless_visible:
#     `visibility::refuse_unless_readable(cap, …)` (list B).
# filter_child_extensions, judge_child:
#     every arm asks `ParentSample.privacy_enforced`, set
#     once in `resolve_child_privacy` (list A).
# preflight_set_tools: both refusals need `write_target`, which
#     `refuse_unless_writable` (list B) leaves `None` unless
#     `cap.enforced()`.
# record_crossing_if_disclosed:
#     records a crossing, refuses nothing; its tier comes
#     from `refuse_unless_writable` or
#     `record_new_session_crossing` (both list B), `None`
#     unless `cap.enforced()`.

# Sites that borrow the privacy module's out-of-reach sentence for a rule that is
# not a tier rule, so the refusal is no existence oracle. The toggle must not turn
# them off.
exempt_not_a_tier_rule() { cat <<'ROWS'
crates/biorouter/src/agents/agent.rs	refuse_unless_direct_subagent_child
crates/biorouter/src/agents/workspace_extension.rs	refuse_unless_direct_subagent_child
ROWS
}
# agent.rs refuse_unless_direct_subagent_child:
#     a coding-agent child's supervision reaches only the
#     subagents it spawned (`enforce_child_supervision_scope`).
# workspace_extension.rs refuse_unless_direct_subagent_child:
#     `McpMeta::workspace_child_scope_only`'s one-hop rule
#     for an injected supervision grant. Lineage, not tier.

refuse_sites=$(scan "$REFUSE" | grep -vE '/privacy/(refusal|path_policy|visibility)\.rs|/knowledge/tier\.rs')
governed=$( { echo "$have_a"; echo "$have_b"; } | sort -u )
all_exempt=$( { exempt; exempt_governed; exempt_not_a_tier_rule; } | sort -u )
unguarded=$(comm -23 <(echo "$refuse_sites") <(echo "$governed") | comm -23 - <(echo "$all_exempt"))
if [ -n "$unguarded" ]; then
  fail "these refuse on privacy grounds while consulting NEITHER the master toggle
      nor a CallCapability:
$unguarded
      Each is an enforcement point the user cannot turn off. Wire it to one axis
      or the other, then add its row to list A or list B AND to the behavioural
      matrix."
else
  ok "every privacy refusal is governed by the toggle or by a capability"
fi
stale=$(comm -13 <(echo "$refuse_sites") <(echo "$all_exempt"))
[ -z "$stale" ] || fail "these exemptions no longer match anything — delete them:
$stale"

# ─────────────────────────────────────────────────────────────────────────────
# (4) The badge is not conditionally unmounted. The wrong implementation is
#     `{enforcementOn && <PrivacyBadge …/>}` at a call site — which no badge
#     unit test can see, because the badge itself is fine.
#
# ⚠ A bare `&&\s*<PrivacyBadge` grep, as the plan's text has it, reports six
#   hits on a CORRECT tree: every one of them guards on the TIER (`{privacyTier
#   && <PrivacyBadge tier={privacyTier} …/>}`), i.e. "the daemon has not told us
#   a tier, so there is nothing to show" — not "enforcement is off, so hide it".
#   The check therefore requires the guard expression to be the same expression
#   passed as `tier`; anything else is the failure it is looking for.
#
# ⚠ The guard may also COMPARE that same expression with a tier literal:
#   `{base.tier !== 'public' && <PrivacyBadge tier={base.tier} />}` in the
#   knowledge base list is DR-18's "Public is quiet". It decides on the tier
#   itself and never on the switch, so it passes. For a literal tier
#   (`tier="private"`), the guard may be an equality with that same literal.
# ⚠ The guard is the WHOLE condition. Until 2026-12-16 the match was not
#   anchored, so `{enforced && tier && <PrivacyBadge tier={tier} />}` passed,
#   because its tail looks like a tier guard.
# ⚠ Read from the syntax tree, not a line at a time (since 2026-12-16). Most
#   call sites open the guard on an earlier line (`{x && (`, then a wrapper, then
#   `<PrivacyBadge`), which a line grep never saw. The check takes each badge's
#   NEAREST enclosing `&&`, `||` or `? :` inside its own function, reads a guard
#   that is a `const` through its initializer (`isPrivate` in the library row is
#   `item.tier === 'private'`), and flags any guard that is not the tier, and any
#   badge in the branch that shows it when the guard is false. A condition
#   further out (a whole dialog section) is judged only on whether it reads the
#   switch, and so is an `if` earlier in any enclosing function (an early
#   return): an `&&`, `||`, `??`, `? :` or `if` anywhere between the badge and
#   the top of its file that calls `usePrivacyTiersEnabled`, `usePrivacyTiersRecord` or
#   `privacyTiersEnabledFromConfig`, names `PRIVACY_TIERS_KEY`, or names a
#   `const` that does, fails. Until 2026-12-16 only the nearest guard was read, so
#   `{tiersOn && (<span>{item.tier && <PrivacyBadge …/>}</span>)}` passed. A
#   wrapper in another file (a parent that renders the whole component only
#   while the switch is on) is not followed. It needs the desktop UI's
#   `typescript` (`npm ci` in `ui/desktop`) and fails, never skips, without it.
# ⚠ Test files are not call sites (a fixture renders a badge to test the row
#   around it), so `*.test.tsx` is skipped, as the Rust scan skips tests. That is
#   why `skillsFill.browser.test.tsx` is not a call site, while the knowledge
#   base list's `base.tier !== 'public'` (`KBManagerDialog.tsx`) is one, and passes.
#
# Exemptions: a guard that is not the tier, read at its call site. Each is keyed
# by file and the guard's own text, so a changed guard is read again:
#   BrowseExtensionsModal `registry`: the badge's tier is
#     `effectivePrivacy(registry, …)`; with no registry there is no tier, and no
#     row either (`filtered` is `[]` until it loads).
#   WorkspaceSettingsDialog `connection`: the badge's tier is `connection.mode`;
#     with no connection there is no mode to show.
#   ExtensionModal `modalType === 'add'`: the Add modal states the tier a new
#     name will produce before the person commits (§13.5, the comment above the
#     badge). The guard is the modal's kind, never the switch.
# ─────────────────────────────────────────────────────────────────────────────
badge_exempt() { cat <<'ROWS'
components/baam/BrowseExtensionsModal.tsx	registry
components/crew/dialogs/WorkspaceSettingsDialog.tsx	connection
components/settings/extensions/modal/ExtensionModal.tsx	modalType === 'add'
ROWS
}
badge_js="$work/badge-guards.js"
cat > "$badge_js" <<'JS'
const fs = require('fs');
const path = require('path');
const root = process.argv[2];
const src = path.join(root, 'ui/desktop/src');
let ts;
try {
  ts = require(path.join(root, 'ui/desktop/node_modules/typescript'));
} catch {
  console.log('the check cannot run: ui/desktop has no typescript (run npm ci there)');
  process.exit(2);
}
const exempt = new Map();
for (const line of (process.env.BADGE_EXEMPT || '').split('\n')) if (line.trim()) exempt.set(line, false);
const norm = (s) => s.replace(/\s+/g, ' ').trim();
const bare = (n) => {
  while (n && ts.isParenthesizedExpression(n)) n = n.expression;
  return n;
};
const files = [];
(function walk(dir) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) walk(p);
    else if (e.name.endsWith('.tsx') && !e.name.endsWith('.test.tsx')) files.push(p);
  }
})(src);
// Whether a destructuring pattern (`const { on } = …`, `const [on] = …`) binds `name`.
function binds(pattern, name) {
  return pattern.elements.some((e) =>
    ts.isOmittedExpression(e) ? false : ts.isIdentifier(e.name) ? e.name.text === name : binds(e.name, name),
  );
}
// `const name = init` among the statements directly in an enclosing body.
function constInit(node, name) {
  for (let n = node.parent; n; n = n.parent) {
    const body = ts.isSourceFile(n) ? n : ts.isFunctionLike(n) && n.body && ts.isBlock(n.body) ? n.body : null;
    if (!body) continue;
    for (const st of body.statements) {
      if (!ts.isVariableStatement(st) || !(st.declarationList.flags & ts.NodeFlags.Const)) continue;
      for (const d of st.declarationList.declarations) {
        if (!d.initializer) continue;
        if (ts.isIdentifier(d.name) ? d.name.text === name : binds(d.name, name)) return d.initializer;
      }
    }
  }
  return null;
}
const K = ts.SyntaxKind;
const COMPARE = new Set([K.EqualsEqualsEqualsToken, K.ExclamationEqualsEqualsToken, K.EqualsEqualsToken, K.ExclamationEqualsToken]);
const EQUAL = new Set([K.EqualsEqualsEqualsToken, K.EqualsEqualsToken]);
function isTierGuard(guard, sf, tier) {
  let g = bare(guard);
  if (!tier.literal && norm(g.getText(sf)) === tier.text) return true;
  if (ts.isIdentifier(g)) g = bare(constInit(g, g.text)) || g;
  if (!tier.literal && norm(g.getText(sf)) === tier.text) return true;
  if (!ts.isBinaryExpression(g) || !COMPARE.has(g.operatorToken.kind)) return false;
  const [l, r] = [bare(g.left), bare(g.right)];
  const lit = ts.isStringLiteral(l) ? l : ts.isStringLiteral(r) ? r : null;
  if (!lit) return false;
  if (tier.literal) return EQUAL.has(g.operatorToken.kind) && `'${lit.text}'` === tier.text;
  return norm((lit === l ? r : l).getText(sf)) === tier.text;
}
// Whether an expression reads the master switch: it calls one of the renderer's
// readers of the switch, names the switch's config key, or names a `const`
// whose initializer does.
const SWITCH_READERS = new Set(['usePrivacyTiersEnabled', 'usePrivacyTiersRecord', 'privacyTiersEnabledFromConfig']);
function readsSwitch(node, seen = new Set()) {
  let found = false;
  (function look(n) {
    if (found || !n) return;
    if (ts.isCallExpression(n)) {
      const callee = ts.isPropertyAccessExpression(n.expression) ? n.expression.name : n.expression;
      if (ts.isIdentifier(callee) && SWITCH_READERS.has(callee.text)) return void (found = true);
    }
    if (ts.isIdentifier(n)) {
      if (n.text === 'PRIVACY_TIERS_KEY') return void (found = true);
      if (!seen.has(n.text)) {
        seen.add(n.text);
        const init = constInit(n, n.text);
        if (init && readsSwitch(init, seen)) return void (found = true);
      }
    }
    if (ts.isFunctionLike(n)) return;
    ts.forEachChild(n, look);
  })(node);
  return found;
}
// Every condition around `node` up to its file, crossing function boundaries
// (a `.map` callback is still rendered by its component): each `&&`, `||` or
// `??` it is the right of, each `? :` branch, each `if` around it, and each
// `if` earlier in an enclosing function's body (an early return).
function enclosingConditions(node) {
  const out = [];
  let child = node;
  for (let cur = node.parent; cur && !ts.isSourceFile(cur); child = cur, cur = cur.parent) {
    const op = ts.isBinaryExpression(cur) && cur.right === child ? cur.operatorToken.kind : null;
    if (op === K.AmpersandAmpersandToken || op === K.BarBarToken || op === K.QuestionQuestionToken) out.push(cur.left);
    if (ts.isConditionalExpression(cur) && (cur.whenTrue === child || cur.whenFalse === child)) out.push(cur.condition);
    if (ts.isIfStatement(cur) && cur.expression !== child) out.push(cur.expression);
    if (ts.isFunctionLike(cur) && cur.body && ts.isBlock(cur.body)) {
      for (const st of cur.body.statements) {
        if (st.pos <= node.pos && node.end <= st.end) break;
        if (ts.isIfStatement(st)) out.push(st.expression);
      }
    }
  }
  return out;
}
let failed = false;
for (const file of files) {
  const text = fs.readFileSync(file, 'utf8');
  if (!text.includes('<PrivacyBadge')) continue;
  const sf = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
  const rel = path.relative(src, file);
  const visit = (n) => {
    if ((ts.isJsxSelfClosingElement(n) || ts.isJsxOpeningElement(n)) && n.tagName.getText(sf) === 'PrivacyBadge') {
      const attr = n.attributes.properties.find((a) => ts.isJsxAttribute(a) && a.name.getText(sf) === 'tier');
      const init = attr && attr.initializer;
      const tier = !init
        ? { literal: false, text: '' }
        : ts.isStringLiteral(init)
          ? { literal: true, text: `'${init.text}'` }
          : { literal: false, text: norm(init.expression ? init.expression.getText(sf) : '') };
      let child = ts.isJsxOpeningElement(n) ? n.parent : n;
      let guard = null;
      let negated = false;
      for (let cur = child.parent; cur && !ts.isSourceFile(cur) && !ts.isFunctionLike(cur); cur = cur.parent) {
        const op = ts.isBinaryExpression(cur) && cur.right === child ? cur.operatorToken.kind : null;
        if (op === K.AmpersandAmpersandToken || op === K.BarBarToken) {
          guard = cur.left;
          negated = op === K.BarBarToken;
          break;
        }
        if (ts.isConditionalExpression(cur) && (cur.whenTrue === child || cur.whenFalse === child)) {
          guard = cur.condition;
          negated = cur.whenFalse === child;
          break;
        }
        child = cur;
      }
      if (guard) {
        const guardText = norm(guard.getText(sf));
        const key = `${rel}\t${guardText}`;
        if (!tier.text || negated || !isTierGuard(guard, sf, tier)) {
          if (exempt.has(key)) exempt.set(key, true);
          else {
            const line = sf.getLineAndCharacterOfPosition(n.getStart(sf)).line + 1;
            console.log(`${rel}:${line}  guard ${negated ? 'false: ' : ''}${guardText}  tier ${tier.text || '(none)'}`);
            failed = true;
          }
        }
      }
      for (const cond of enclosingConditions(ts.isJsxOpeningElement(n) ? n.parent : n)) {
        if (!readsSwitch(cond)) continue;
        const line = sf.getLineAndCharacterOfPosition(n.getStart(sf)).line + 1;
        console.log(`${rel}:${line}  an enclosing condition reads the switch: ${norm(cond.getText(sf))}`);
        failed = true;
      }
    }
    ts.forEachChild(n, visit);
  };
  visit(sf);
}
for (const [key, used] of exempt) {
  if (!used) {
    console.log(`stale exemption, it matches no badge: ${key}`);
    failed = true;
  }
}
process.exit(failed ? 1 : 0);
JS
bad_guards=$(BADGE_EXEMPT="$(badge_exempt)" "$NODE" "$badge_js" "$ROOT" 2>&1)
badge_rc=$?
if [ "$badge_rc" -ne 0 ]; then
  fail "a call site decides whether the badge appears on something other than the
      tier itself — the badge must render unconditionally and vary its own
      presentation (paths under ui/desktop/src):
${bad_guards:-the badge check exited $badge_rc and printed nothing}"
else
  ok "no call site hides the badge on anything but the absence of a tier"
fi

[ "$rc" -eq 0 ] && echo "Task 30 toggle inventory: PASS" || echo "Task 30 toggle inventory: FAIL"
exit "$rc"
