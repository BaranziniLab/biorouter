import type { Outcome, RowState, StepResult } from '../../api';
import { modelCheckRowCopy, statusWords } from './copy';
import { ModelCheckList } from './ModelCheckList';
import { useExtensionsListIfProvided } from '../ConfigContext';
import { CAPABILITIES, yieldsToPersonsOwn } from '../settings/capabilities/capabilities';

/**
 * A model check in the chat: what the row of a `models__change` check (or setup), or of a
 * `models__read` `checks`, says and draws in place of the result's raw JSON (models page design,
 * "Where results show"). The list is `ModelCheckList`, the one the Models page draws.
 */

/** The `_meta` key a running check's progress carries its models under (`tool_host.rs`). */
export const CHECK_PROGRESS_META = 'biorouter/model-check';

/** One checked model. */
interface CheckedModel {
  /** Its provider's display name, then its model: "OpenAI gpt-4o". */
  name: string;
  outcome: Outcome;
  steps: StepResult[];
  /** What to do about it, in Biorouter's words. */
  fix: string | null;
  /** What the check says about itself: its settings changed while it ran. */
  note: string | null;
}

/** What one check's row draws. */
export interface ModelCheckView {
  models: CheckedModel[];
  /** The models still under way, each a line of its own. */
  running: string[];
  /** The call answered before its check ended. */
  unfinished: boolean;
}

type Json = Record<string, unknown>;

const record = (value: unknown): Json | null =>
  typeof value === 'object' && value !== null && !Array.isArray(value) ? (value as Json) : null;

const text = (value: unknown): string | null => (typeof value === 'string' && value ? value : null);

const list = (value: unknown): unknown[] => (Array.isArray(value) ? value : []);

/** A check's outcome is a row's state on the Models page, in the same word. */
const OUTCOME_STATE: Record<Exclude<Outcome, 'skipped'>, RowState> = {
  passed: 'works',
  warning: 'limited',
  failed: 'needs_attention',
};

const outcomeOf = (value: unknown): Outcome | null =>
  value === 'skipped' || (typeof value === 'string' && value in OUTCOME_STATE)
    ? (value as Outcome)
    : null;

const outcomeWord = (outcome: Outcome): string =>
  outcome === 'skipped' ? modelCheckRowCopy.stopped : statusWords[OUTCOME_STATE[outcome]];

/**
 * Whether a call's row draws a check. `theirs` says a `models` extension of the person's own holds
 * the key ({@link useModelSetupIsTheirs}): the daemon then offers no Model setup, so a `models__`
 * call is theirs and its row is drawn as any tool's is.
 */
export function isModelCheckCall(name: string, args: Json | undefined, theirs = false): boolean {
  if (theirs) return false;
  const action = args?.action;
  return (
    (name === 'models__change' && (action === 'check' || action === 'set_up_provider')) ||
    (name === 'models__read' && action === 'checks')
  );
}

const MODEL_SETUP = CAPABILITIES.find((capability) => capability.key === 'models');

/**
 * Whether the `models` key is a person's own extension's, told by the configuration
 * (`/config/extensions`), never by a tool's name. False until the configuration is read and
 * outside a `ConfigProvider`.
 */
export function useModelSetupIsTheirs(): boolean {
  const extensions = useExtensionsListIfProvided();
  return MODEL_SETUP !== undefined && yieldsToPersonsOwn(MODEL_SETUP, extensions, extensions);
}

/** A finished `ModelCheck`, named for the person. */
function checkedModel(name: string, check: Json, model: unknown, note: unknown): CheckedModel {
  const steps = list(check.steps).flatMap((value): StepResult[] => {
    const step = record(value);
    const outcome = outcomeOf(step?.outcome);
    const label = text(step?.name);
    if (!step || !outcome || !label) return [];
    return [{ name: label, outcome, sentence: text(step.sentence) ?? '', elapsed_ms: 0 }];
  });
  const modelName = text(check.model) ?? text(model);
  return {
    name: modelName && modelName !== name ? `${name} ${modelName}` : name,
    outcome: outcomeOf(check.outcome) ?? 'skipped',
    steps,
    fix: text(check.fix),
    note: text(note),
  };
}

/**
 * The check a tool result carries: a job (`check`), a job beside what was saved
 * (`set_up_provider`), or the last result of each model (`checks`). `null` when it carries none,
 * so the row draws the result as any other.
 */
export function parseModelCheckResult(result: Json | null): ModelCheckView | null {
  if (!result) return null;
  const job = record(result.check) ?? result;
  const view: ModelCheckView = { models: [], running: [], unfinished: job.running === true };
  for (const value of list(job.targets)) {
    const progress = record(value);
    const target = record(progress?.target);
    const name = text(progress?.name) ?? text(target?.provider);
    if (!progress || !name) continue;
    const check = record(progress.result);
    if (check) {
      view.models.push(checkedModel(name, check, target?.model, progress.note));
    } else if (progress.phase === 'stopped') {
      view.models.push(checkedModel(name, {}, target?.model, null));
    } else {
      view.unfinished = true;
    }
  }
  for (const value of list(result.results)) {
    const row = record(value);
    const check = record(row?.last_check);
    const name = text(row?.display_name);
    if (check && name) view.models.push(checkedModel(name, check, null, null));
  }
  return view.models.length > 0 || view.unfinished ? view : null;
}

/** The check under way, from the newest progress notification's `_meta`. */
export function parseModelCheckProgress(meta: unknown): ModelCheckView | null {
  const view: ModelCheckView = { models: [], running: [], unfinished: false };
  for (const value of list(record(meta)?.[CHECK_PROGRESS_META])) {
    const model = record(value);
    const name = text(model?.name);
    if (!model || !name) continue;
    const doing = text(model.doing);
    if (doing) view.running.push(`${name}: ${doing}`);
    else if (model.phase === 'done' || model.phase === 'stopped')
      view.models.push(checkedModel(name, model, null, null));
  }
  return view.models.length > 0 || view.running.length > 0 ? view : null;
}

/** "Checking 3 models", "Checking OpenAI gpt-4o", "Setting up OpenAI": the row's verb and subject. */
export function summarizeModelCheckCall(args: Json | undefined, result: Json | null): string {
  const models = parseModelCheckResult(result)?.models ?? [];
  const only = models.length === 1 ? models[0].name : null;
  switch (args?.action) {
    case 'set_up_provider':
      return modelCheckRowCopy.settingUp(only);
    case 'checks':
      return modelCheckRowCopy.reading;
    default:
      return modelCheckRowCopy.checking(
        only,
        models.length || list(record(args?.params)?.targets).length
      );
  }
}

/**
 * The finished row's meta: the status word of one model, else how many of several need a look,
 * or that they all work. Short, because the label it follows shares a narrow pane with it.
 */
export function modelCheckMeta(view: ModelCheckView): string | null {
  if (view.models.length === 1) return outcomeWord(view.models[0].outcome);
  const count = (...outcomes: Outcome[]) =>
    view.models.filter((model) => outcomes.includes(model.outcome)).length;
  const attention = count('warning', 'failed');
  const stopped = count('skipped');
  const working = count('passed');
  const parts = [
    ...(attention > 0 ? [modelCheckRowCopy.count.attention(attention)] : []),
    ...(stopped > 0 ? [modelCheckRowCopy.count.stopped(stopped)] : []),
  ];
  if (parts.length > 0) return parts.join(', ');
  return working > 0 ? modelCheckRowCopy.count.working(working) : null;
}

/** A model as one line of the list: its status word, or what to do about it. */
function modelLine(model: CheckedModel): StepResult {
  const problem = model.steps.find((step) => step.outcome === model.outcome)?.sentence;
  const sentence =
    model.outcome === 'warning' || model.outcome === 'failed'
      ? (model.fix ?? problem ?? outcomeWord(model.outcome))
      : outcomeWord(model.outcome);
  return {
    name: model.name,
    outcome: model.note ? 'warning' : model.outcome,
    sentence: model.note ?? sentence,
    elapsed_ms: 0,
  };
}

/**
 * The well of a check's row. One model reads as its steps, the Models page's own readout of it,
 * with what to do under them; several read as one line each. A result that withholds a private
 * model's steps from a public chat gives every step the same sentence, so it reads as one line.
 */
export function ModelCheckToolSummary({ view }: { view: ModelCheckView }) {
  const alone = view.models.length === 1 && view.running.length === 0 && !view.unfinished;
  const only = alone ? view.models[0] : null;
  const sentences = new Set(only?.steps.map((step) => step.sentence));
  const withheld = only !== null && only.steps.length > 1 && sentences.size === 1;
  if (only && only.steps.length > 0 && !withheld) {
    const after = only.note ?? only.fix;
    return (
      <>
        <ModelCheckList steps={only.steps} />
        {after && !sentences.has(after) ? (
          <p className="br-model-check__fix" data-testid="model-check-fix">
            {after}
          </p>
        ) : null}
      </>
    );
  }
  return (
    <>
      <ModelCheckList
        steps={view.models.map(modelLine)}
        running={view.running}
        label={modelCheckRowCopy.list}
      />
      {view.unfinished ? (
        <p className="br-model-check__fix">{modelCheckRowCopy.unfinished}</p>
      ) : null}
    </>
  );
}
