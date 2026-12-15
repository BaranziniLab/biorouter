import { useCallback, useEffect, useState } from 'react';
import { StoredSwitch } from '../StoredSwitch';
import { SettingRow } from '../../ui/setting-row';
import { Button } from '../../ui/button';
import { Input } from '../../ui/input';
import { Note } from '../../ui/note';
import { useConfig } from '../../ConfigContext';
import { disclosureTitle, useDisclosure, type DisclosureCopy } from '../../privacy/disclosureCopy';
import { DisclosureProse } from '../../privacy/DisclosureProse';
import { privacyTiersOffCopy } from '../../privacy/privacyTiersOffCopy';
import { RecordedIn } from '../../privacy/RecordedIn';
import { useOptionalModelAndProvider } from '../../ModelAndProviderContext';
import { useBoundProviderTier } from '../../privacy/useBoundProviderTier';
import {
  DISABLE_PHRASE,
  PRIVACY_TIERS_KEY,
  PRIVACY_TIERS_RECORD_KEY,
  privacyTiersEnabledFromConfig,
  privacyTiersRecordFromConfig,
  type PrivacyTiersRecord,
} from './privacyTiers';
import { currentModelRowCopy, privacyOffStripCopy, privacyRowCopy } from './copy';
import { SETTINGS_SECTION_IDS } from '../settingsSections';
import { modelDisplayName } from '../../bottom_menu/modelLabel';

// Re-exported so the panel stays the name every existing importer already
// reaches for; the definitions live in `privacyTiers.ts` because
// `ConfigContext` and `PrivacyBadge` read them too and must not import a
// settings screen.
export { DISABLE_PHRASE, PRIVACY_TIERS_KEY, privacyTiersEnabledFromConfig };

/**
 * Settings → Privacy (issue #56, DR-15).
 *
 * ONE switch, on by default, governing the whole privacy-tier feature. Turning
 * it **off** requires typing {@link DISABLE_PHRASE} and shows, verbatim, all
 * four sentences below — the third and fourth are the ones a user cannot
 * reconstruct for themselves and are why this is a typed confirmation rather
 * than a switch.
 *
 * ⚠ The knowledge-base barrier is NOT carved out of this. An earlier draft kept
 * it enforced regardless, on the grounds that a KB carries session contents and
 * has no declassification path (AR-1). That reasoning survives as a *cost* and
 * is why the copy names knowledge bases explicitly — but it is no longer an
 * exception. A user who turns the feature off gets a machine on which a public
 * model can read a private base, and the dialog says so in those words.
 */
export default function PrivacyPanel() {
  const { read, upsert, config } = useConfig();
  // Task 30A (DR-17 req. 3). ⚠ Unconditional — the copy is fetched and shown in
  // BOTH toggle positions. Passing `enabled` here would be the plausible wrong
  // implementation: it would take the disclosure away in exactly the
  // configuration where the exposure is largest.
  const { copy: disclosure } = useDisclosure();
  // Started from the config cache when it already holds the daemon's answer, which is the snapshot
  // every badge and the composer's off note paint from (`usePrivacyTiersEnabled`): the daemon
  // always serves this key, so it is present exactly when the cache has loaded, and a panel that
  // started from `null` on every visit to the App tab drew this one switch late (vision round 8,
  // V4-R7-2). The read below still runs on mount and replaces the seed, and the switch only ever
  // shows what the daemon HOLDS: a seed is the daemon's own last answer, never a guess.
  const cachedSwitch = config?.[PRIVACY_TIERS_KEY];
  const [enabled, setEnabled] = useState<boolean | null>(() =>
    cachedSwitch === undefined ? null : privacyTiersEnabledFromConfig(cachedSwitch)
  );
  const [record, setRecord] = useState<PrivacyTiersRecord | null>(() =>
    cachedSwitch === undefined
      ? null
      : privacyTiersRecordFromConfig(config?.[PRIVACY_TIERS_RECORD_KEY])
  );
  const [confirming, setConfirming] = useState(false);
  const [typed, setTyped] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  // H3. How the switch got its value and where it is recorded — the
  // explanation, never the state: a failed read leaves `null`, which drops the
  // "how" from the strip and never the strip itself.
  const readRecord = useCallback(async () => {
    try {
      setRecord(privacyTiersRecordFromConfig(await read(PRIVACY_TIERS_RECORD_KEY, false)));
    } catch {
      setRecord(null);
    }
  }, [read]);

  const refresh = useCallback(async () => {
    try {
      setEnabled(privacyTiersEnabledFromConfig(await read(PRIVACY_TIERS_KEY, false)));
    } catch {
      // An unreadable key resolves to ON, exactly as the daemon's loader does:
      // the failure of a read must not be a way to *display* the feature as off.
      setEnabled(true);
    }
    await readRecord();
  }, [read, readRecord]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const write = useCallback(
    async (on: boolean) => {
      setBusy(true);
      setError(null);
      try {
        // The confirmation rides on every write of this key, in both directions.
        // The daemon refuses a BARE upsert of it whichever value is being
        // written, so turning protection back ON needs the phrase too — which
        // costs the user nothing, because the panel supplies it, and keeps the
        // daemon's rule to a single unconditional branch.
        await upsert(PRIVACY_TIERS_KEY, on ? 'on' : 'off', false, DISABLE_PHRASE);
        // P-05. NEVER `setEnabled(on)` — that is the value the user ASKED for,
        // and this switch may only ever show the value the daemon HOLDS.
        //
        // A resolved write is not proof the write landed: the master switch is
        // the one key `/config/upsert` can refuse after accepting the request
        // (DR-20's operating-system authentication is raised inside the
        // handler), and any future refusal that the client failed to raise as
        // an exception would be painted here as a successful disable. So the
        // panel asks rather than assumes, and a disagreement is reported as a
        // refusal instead of being displayed as a success.
        const applied = privacyTiersEnabledFromConfig(await read(PRIVACY_TIERS_KEY, false));
        setEnabled(applied);
        // The write moved the record too: a strip still quoting the previous
        // launch's "outside the app" beside the user's own flip would be false.
        await readRecord();
        if (applied !== on) {
          setError(
            'Biorouter did not apply that change. Privacy tiers are still ' +
              (applied ? 'on' : 'off') +
              '. Nothing was changed.'
          );
          return;
        }
        setConfirming(false);
        setTyped('');
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
        // Re-read rather than assume: a refused write leaves the daemon's value
        // where it was, and the switch must not be left showing what the user
        // asked for instead of what is true.
        await refresh();
      } finally {
        setBusy(false);
      }
    },
    [upsert, read, readRecord, refresh]
  );

  // `null` until the daemon has answered. This is NOT "off": every branch below that means off
  // asks `off`, never `!enabled`, so a panel that has not heard yet claims nothing about the
  // switch (it draws no enforcement-off strip and no "not being stopped" line).
  const off = enabled === false;

  const offCopy = privacyTiersOffCopy(record);

  return (
    // `data-privacy-panel` marks this section's root so SettingsView's suite
    // can assert WHERE it sits among its siblings, not merely that it mounted.
    <section
      id={SETTINGS_SECTION_IDS.privacy}
      // Named like every `SettingSection`, so a screen reader lists it among the page's regions.
      aria-labelledby={`${SETTINGS_SECTION_IDS.privacy}-title`}
      className="biorouter-settings-section"
      data-privacy-panel
      // A deep link washes the switch it names, not the model row above it (SettingsView).
      data-deep-link-row="privacy.tiers"
      aria-busy={enabled === null || undefined}
    >
      {/* No description paragraph under the heading, and none between the rows: this section is two
          one-line rows like every other (owner, 2026-12-14). Its statement of scope is the served
          disclosure, behind the first row's help mark. */}
      {/* The header takes the shared section-header geometry (`br-setting-section-header`: the
          12px inset every other section's caps label has), so PRIVACY lines up with GENERAL
          and the rest instead of standing 12px to their left. The boxes below keep the
          column's own edge, as every row's hover fill does. */}
      <div className="biorouter-settings-section-header br-setting-section-header">
        <h2
          id={`${SETTINGS_SECTION_IDS.privacy}-title`}
          className="br-setting-section-title text-section text-text-default"
        >
          Privacy
        </h2>
      </div>

      {off && (
        // H3: the headline, the HOW and the path are the composer note's own
        // (`privacyTiersOffCopy`) — its one control lands here, and the two
        // must not tell the user different stories. The consequence stays
        // this panel's, which says more than the composer has room for. The
        // state (headline, how, where it is recorded) is the visible line; the
        // consequence is one click away under "What this means" (owner,
        // 2026-11-13). A state, so it stays on the page while the help folds.
        <Note
          tone={offCopy.tone}
          role="status"
          testId="privacy-enforcement-off-strip"
          className="mb-2 min-w-0"
          detailsLabel={privacyOffStripCopy.whatThisMeans}
          details={
            <p>
              Nothing on this machine is separating private chats, extensions or knowledge bases
              from public models, and Biorouter is not recording which chats touch private material.
              Every badge in the app reads <em>enforcement off</em> while this is the case. Turning
              them back on restores them for what is already marked private.
            </p>
          }
        >
          <strong className="font-semibold">{offCopy.headline}</strong>{' '}
          {offCopy.how && <>{offCopy.how} </>}
          <RecordedIn path={offCopy.path} />
        </Note>
      )}

      <div className="biorouter-settings-list">
        {/*
          Issue #56, DR-17 requirement 3: the permanent statement of what a
          non-private model can reach.

          ⚠ Three things about this row are load-bearing.

          1. It is ABOVE the switch. A user who reads only the first thing on the
             screen has to meet the limit before the control.
          2. It renders in BOTH toggle positions. DR-15 turns off gates, the
             ratchet and refusals; it does not turn off the truth, and with
             enforcement off the exposure is larger, not smaller.
          3. Every word of the statement comes from the daemon. There is no
             fallback string: if the copy cannot be fetched the row has no help
             mark, because inventing prose here is the drift the one-definition
             rule exists to prevent.

          The statement itself is the row's help (InfoTip's `card`). At rest it was a
          110-word box, and the owner asked for it behind the question mark like
          every other explanation (2026-12-14). What must be seen without asking is
          the row's value: the model's name and which side of the line it is on. The
          words stay in the page for a screen reader, and this panel is not their only
          carrier (the list is in `ui/info-tip.tsx`, beside the rule it bends).
        */}
        <SettingRow
          data-setting-exempt="what is in force, not a control: the model is changed on the Models page"
          data-testid="privacy-current-model"
          label={currentModelRowCopy.label}
          value={<CurrentModel />}
          helpCard={
            disclosure ? <NonPrivateModelStatement copy={disclosure} off={off} /> : undefined
          }
        />
        {/* ⚠ The help is two clauses, not three, and the third is the reason. It used to end
            "and can't reach your knowledge bases through the shell", which is false: the general
            filesystem read-deny did not ship, and the served disclosure above says so. A panel
            contradicting the disclosure it carries is worse than either statement alone.
            The switch also hears this explanation through `aria-describedby`. */}
        {/* While the daemon has not answered, the row is already here with its switch held at its
            place and not painted (`StoredSwitch`). The panel used to stand in a 64px skeleton for
            the whole section and swap it for the header and rows when the answer came, which moved
            every row below it on each open of Settings (vision round 2, V4-R2-1). The header and the
            model row do not wait on the switch: only the strip, the statement's "not being stopped"
            line and the switch's value depend on the answer. */}
        <SettingRow
          data-setting-id="privacy.tiers"
          label={privacyRowCopy.label}
          help={privacyRowCopy.help}
        >
          <StoredSwitch
            checked={enabled}
            disabled={busy}
            onCheckedChange={(next) => {
              if (next) {
                void write(true);
              } else {
                // Off is the direction that needs the typed confirmation; on is a
                // plain flip, because raising protection needs no ceremony.
                setConfirming(true);
                setTyped('');
                setError(null);
              }
            }}
          />
        </SettingRow>
      </div>

      {/*
        P-05. The refusal lives HERE, at section level, not inside the
        confirmation dialog it used to be nested in.

        Both directions of this switch can be refused by the daemon, but only
        the OFF direction opens the dialog. So while the message was nested, a
        failed *enable* — the direction that restores protection — printed
        nothing at all: the switch flicked back to off and the user was left to
        infer that their click had been dropped. A control whose failure is
        silent in one direction is the same defect as one whose failure is
        silent in both.
      */}
      {error && (
        <Note tone="danger" role="alert" testId="privacy-toggle-error" className="mt-3 min-w-0">
          {error}
        </Note>
      )}

      {/*
        ⚠ **This stays INLINE. It is not moved onto `DangerousConfirmDialog`,
        and the reason is P-05's own comment two blocks above.**

        The refusal that answers this confirmation renders at SECTION level,
        because both directions of the switch can be refused and only the OFF
        direction opens a confirmation — nesting the message inside it made a
        failed *enable* print nothing at all. A modal reintroduces exactly that
        defect from the other side: an open Radix `DialogContent` marks the rest
        of the document `aria-hidden`, so the section-level refusal would be
        behind the dialog that caused it, and unreachable to a screen reader.

        Measured rather than assumed: with a `DialogContent` open, a probe
        rendering `role="alert"` and the switch outside it found NEITHER through
        `getByRole` (five nodes take `aria-hidden="true"`). Three assertions in
        `PrivacyPanel.test.tsx` fail on that, and each is guarding a real
        property: the refusal is reported, the switch shows what is TRUE, and
        both controls come back out of `busy`.

        So the box is corrected in place instead: the element radius, the type
        roles, both footer buttons on the 32px rung, and the subtle fill every
        in-page box wears now (owner message 13, R-27) in place of an outline.
        It is the neutral Note's recipe by hand, because a Note folds past eight
        lines and this box must show all of its words: `bg-background-fill`, the
        1px edge kept TRANSPARENT (forced colours draw it; nothing moves), and
        `br-fill-surface`, so the phrase field and Cancel rest one ground back on
        the page instead of fill on fill.
      */}
      {confirming && (
        <div
          data-testid="privacy-disable-confirm"
          className="br-fill-surface mt-3 space-y-2 rounded-element border border-transparent bg-background-fill px-3 py-2.5"
        >
          <p className="text-label text-text-default">
            This turns off <strong className="font-semibold">every</strong> privacy guardrail on
            this machine, for every chat.
          </p>
          {/* The three consequences, word for word, as a list so they scan (spec §3.13; the
              words are locked, vocabulary rule 9). ⚠ The shell clause stays OUT of this list,
              and that is the point. Everything here is a consequence of turning the switch
              off, so listing shell reads among them told the user they were prevented while
              it was on. They are not: §9.5's filesystem read-deny did not ship. Naming it
              separately keeps the warning honest in both directions: the list stays true, and
              the thing that is never blocked is still disclosed rather than quietly dropped. */}
          <ul className="list-disc space-y-1 pl-5 text-supporting text-text-default">
            <li>
              Public models will be able to call your private extensions, read private chat history,
              and read and write your knowledge bases.
            </li>
            <li>
              <strong className="font-semibold">
                While it is off, Biorouter stops recording which chats touched private material.
              </strong>
            </li>
            <li>
              Turning it back on will protect what is already marked private, but it cannot go back
              and mark anything that happened while it was off.
            </li>
          </ul>
          <p className="text-supporting text-text-default">
            Reading your saved chats, memories and Biorouter applications off the disk through the
            shell is not blocked either way.
          </p>
          <label className="block text-supporting text-text-muted" htmlFor="privacy-disable-phrase">
            Type <code>{DISABLE_PHRASE}</code> to continue.
          </label>
          <Input
            id="privacy-disable-phrase"
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            placeholder={DISABLE_PHRASE}
            aria-label="Confirmation phrase"
            data-setting-id="privacy.tiers"
          />
          <div className="biorouter-settings-control-strip">
            <Button
              variant="destructive"
              // EXACT comparison, matching the daemon's. A case-insensitive or
              // trimmed match here would let the panel send a phrase the daemon
              // then refuses, which surfaces as an unexplained 403.
              disabled={typed !== DISABLE_PHRASE || busy}
              onClick={() => void write(false)}
            >
              Turn off privacy tiers
            </Button>
            <Button
              variant="secondary"
              onClick={() => {
                setConfirming(false);
                setTyped('');
                setError(null);
              }}
            >
              Cancel
            </Button>
          </div>
        </div>
      )}
    </section>
  );
}

/**
 * The served statement, whole: its title, its paragraphs and, while enforcement is off, the one
 * line that keeps the last of them true.
 */
function NonPrivateModelStatement({ copy, off }: { copy: DisclosureCopy; off: boolean }) {
  return (
    <>
      {/* The subject the prose refers to.
          `copy.long` opens "It is not HIPAA-compliant, …" and the modal binds that
          "It" with the served heading above it. The heading is the served
          template, not a sentence written here, so the one-definition rule holds.
          Only the substitution differs: the modal names the provider it is about
          to open, and this panel is about the whole class, so the class is what
          fills the slot. */}
      {/* W2-PRV-14: the settings copy is about the CLASS. The dialog's copy says
          "this model" and "this chat", and on this panel, shown whatever is bound,
          a person on a private model read that as their own. The bound model's
          tier is the row's own value. The dialog's copy is the fallback for a
          daemon that predates it. */}
      <p className="text-label text-text-default">
        {copy.settingsTitle ?? disclosureTitle(copy, 'A non-private model')}
      </p>
      <DisclosureProse text={copy.settings ?? copy.long} />
      {off && (
        // The served copy names three things Biorouter "does stop". With the
        // master switch off it stops none of them, so reprinting that paragraph
        // unqualified would be a false statement on the very screen the user
        // turned it off from. It stays beside "those three" rather than on the
        // page, where the strip already says the tiers are off.
        <p>
          <strong className="font-semibold">
            Those three are not being stopped right now. Privacy tiers are off on this machine.
          </strong>
        </p>
      )}
    </>
  );
}

/**
 * W2-PRV-14: the model in force and which side of the line it is on, beside the statement about
 * non-private models, so nobody has to guess whether it is about them. The tier is a word in the
 * page's own ink, for Public as for Private: a fact to read at a glance, not an alarm. Only the
 * name gives way to a narrow row, never the tier.
 */
function CurrentModel() {
  const modelContext = useOptionalModelAndProvider();
  if (!modelContext) return null;
  if (modelContext.currentModel) return <CurrentModelTier model={modelContext.currentModel} />;
  // No model is "not known" until the configuration has been read, and only then "not set".
  return modelContext.modelConfigStatus === 'ready' ? <>{currentModelRowCopy.none}</> : null;
}

function CurrentModelTier({ model }: { model: string }) {
  const tier = useBoundProviderTier();
  const name = modelDisplayName(model);
  // An unresolved tier is left out: it is never stated as public, or as anything else.
  if (tier !== 'private' && tier !== 'public') return <>{name}</>;
  return (
    <span className="flex min-w-0">
      <span className="min-w-0 truncate">{name}</span>
      <span className="shrink-0 whitespace-pre">
        {' · '}
        <span className="text-text-default">{currentModelRowCopy.tier[tier]}</span>
      </span>
    </span>
  );
}
