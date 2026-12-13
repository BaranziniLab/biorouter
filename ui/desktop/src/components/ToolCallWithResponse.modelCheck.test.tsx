/**
 * A model check in a chat (models page design, "Where results show"): while it runs, the row's
 * line says which model and which step, over a list of the models; when it is done, the row holds
 * that list, the Models page's own `ModelCheckList`, in place of the result's JSON.
 */
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import type { ModelCheck, Outcome, StepResult, TargetProgress } from '../api';
import ToolCallWithResponse from './ToolCallWithResponse';
import { CHECK_PROGRESS_META } from './models/ModelCheckToolSummary';
import type {
  NotificationEvent,
  ToolRequestMessageContent,
  ToolResponseMessageContent,
} from '../types/message';
import type { FixedExtensionEntry } from './ConfigContext';

/** The configured extensions, as `/config/extensions` lists them; none by default. */
const configured = vi.hoisted(() => ({ list: [] as unknown[] }));
vi.mock('./ConfigContext', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./ConfigContext')>()),
  useExtensionsListIfProvided: () => configured.list as FixedExtensionEntry[],
}));

type Args = { action: string; params?: Record<string, unknown> };

const request = (name: string, args: Args): ToolRequestMessageContent => ({
  type: 'toolRequest',
  id: 'model-check',
  toolCall: { status: 'success', value: { name, arguments: args } },
});

const step = (name: string, outcome: Outcome, sentence: string): StepResult => ({
  name,
  outcome,
  sentence,
  elapsed_ms: 10,
});

/** A finished target, as the daemon's tool result carries it (`tool_host::job_result`). */
function target(
  name: string,
  outcome: Outcome,
  steps: StepResult[],
  extra: Partial<ModelCheck> = {},
  progress: Partial<TargetProgress> = {}
) {
  const id = { kind: 'chat' as const, provider: name.toLowerCase(), model: null };
  return {
    name,
    target: id,
    phase: 'done',
    result: {
      target: id,
      outcome,
      steps,
      started_at: '2026-12-06T10:00:00Z',
      checked_at: '2026-12-06T10:00:02Z',
      ...extra,
    },
    ...progress,
  };
}

const OPENAI = target(
  'OpenAI',
  'passed',
  [step('Key', 'passed', 'Accepted'), step('Reply', 'passed', 'Answered in 0.8 s')],
  { model: 'gpt-4o' }
);
const VERSA = target(
  'Versa API Azure',
  'failed',
  [
    step('Key', 'failed', 'Versa API Azure did not accept the key'),
    step('Reply', 'skipped', 'Not run'),
  ],
  {
    model: 'gpt-5.5',
    fix: 'Enter the key again with Set up… (Models > Chat models).',
  }
);

const job = (...targets: unknown[]) => ({
  id: 'job-1',
  done: true,
  stopped: false,
  started_at: '2026-12-06T10:00:00Z',
  targets,
});

function finished(
  result: unknown,
  { name = 'models__change', args = { action: 'check' } as Args } = {}
) {
  return render(
    <ToolCallWithResponse
      isCancelledMessage={false}
      toolRequest={request(name, args)}
      toolResponse={{
        type: 'toolResponse',
        id: 'model-check',
        toolResult: {
          status: 'success',
          value: {
            isError: false,
            content: [
              {
                type: 'text',
                text: typeof result === 'string' ? result : JSON.stringify(result),
              },
            ],
          },
        },
      }}
      onOpenArtifact={vi.fn()}
    />
  );
}

/** One line per item of the list: its outcome, then everything a reader hears of it. */
const items = () =>
  screen
    .queryAllByTestId('model-check-step')
    .map((item) => `${item.getAttribute('data-outcome')}: ${item.textContent}`);

const meta = (container: HTMLElement) =>
  container.querySelector('.br-transcript-row-meta')?.textContent ?? null;

describe('a finished model check', () => {
  it('lists each model on one line, what works and what to do about the rest', () => {
    const { container } = finished(job(OPENAI, VERSA));
    expect(screen.getByText('Checked 2 models')).toBeInTheDocument();
    expect(meta(container)).toBe('· 1 needs attention');
    expect(items()).toEqual([
      'passed: OpenAI gpt-4o, PassedWorks',
      'failed: Versa API Azure gpt-5.5, FailedEnter the key again with Set up… (Models > Chat models).',
    ]);
    expect(screen.getByRole('list', { name: 'Models checked' })).toBeInTheDocument();
    // Never the JSON, and never the failure's red.
    expect(container).not.toHaveTextContent(/"targets"|started_at|job-1/);
    expect(container.innerHTML).not.toMatch(/text-danger|red-|critical/);
  });

  it('reads one model as its steps, the Models page’s own list, and what to do under them', () => {
    const { container } = finished(job(VERSA));
    expect(screen.getByText('Checked Versa API Azure gpt-5.5')).toBeInTheDocument();
    expect(meta(container)).toBe('· Needs attention');
    expect(items()).toEqual([
      'failed: Key, FailedVersa API Azure did not accept the key',
      'skipped: Reply, SkippedNot run',
    ]);
    expect(screen.getByTestId('model-check-fix')).toHaveTextContent(
      'Enter the key again with Set up… (Models > Chat models).'
    );
  });

  it('shows the list without a click, and closes on one', () => {
    finished(job(OPENAI, VERSA));
    expect(items()).toHaveLength(2);
    fireEvent.click(screen.getByRole('button', { name: /Checked 2 models/ }));
    expect(items()).toEqual([]);
  });

  it('reads a setup’s check beside what it saved', () => {
    const { container } = finished(
      { saved: ['OPENAI_API_KEY'], saved_without_a_check: false, check: job(OPENAI) },
      { args: { action: 'set_up_provider', params: { provider: 'openai' } } }
    );
    expect(screen.getByText('Set up OpenAI gpt-4o')).toBeInTheDocument();
    expect(meta(container)).toBe('· Works');
    expect(items()).toEqual([
      'passed: Key, PassedAccepted',
      'passed: Reply, PassedAnswered in 0.8 s',
    ]);
    expect(container).not.toHaveTextContent('OPENAI_API_KEY');
  });

  it('keeps a read of earlier checks closed until it is opened', () => {
    finished(
      {
        results: [
          { id: 'chat/openai', display_name: 'OpenAI', state: 'works', last_check: OPENAI.result },
        ],
      },
      { name: 'models__read', args: { action: 'checks' } }
    );
    expect(items()).toEqual([]);
    fireEvent.click(screen.getByRole('button', { name: /Read model checks/ }));
    expect(items()).toEqual([
      'passed: Key, PassedAccepted',
      'passed: Reply, PassedAnswered in 0.8 s',
    ]);
  });

  it('says a withheld private model’s result once, not once per step', () => {
    const withheld = 'Open Models > Chat models for details';
    finished(
      job(
        target(
          'Versa API Azure',
          'failed',
          [step('Key', 'failed', withheld), step('Reply', 'skipped', withheld)],
          { fix: withheld }
        )
      )
    );
    expect(items()).toEqual([`failed: Versa API Azure, Failed${withheld}`]);
  });

  it('says a stopped model and one whose settings changed for what they are', () => {
    finished(
      job(
        { ...target('OpenAI', 'passed', []), phase: 'stopped', result: null },
        target(
          'Ollama',
          'passed',
          [],
          {},
          { note: 'Settings changed while checking; check again.' }
        )
      )
    );
    expect(items()).toEqual([
      'skipped: OpenAI, SkippedStopped',
      'warning: Ollama, WarningSettings changed while checking; check again.',
    ]);
  });

  it('never spins once the call has answered', () => {
    const { container } = finished({ job_id: 'job-1', running: true, note: 'Still running.' });
    expect(screen.getByText('The check was still running.')).toBeInTheDocument();
    expect(container.querySelector('[data-outcome="running"]')).toBeNull();
  });

  it('draws a result it cannot read as any other result', () => {
    finished('No check ran.');
    expect(items()).toEqual([]);
    fireEvent.click(screen.getByRole('button', { name: /Checked models/ }));
    expect(screen.getByText('No check ran.')).toBeInTheDocument();
  });

  it('leaves every other Model setup call as it was', () => {
    finished(
      { default: { provider: 'openai', model: 'gpt-4o' } },
      { args: { action: 'set_default' } }
    );
    expect(items()).toEqual([]);
    expect(screen.queryByText(/Checked/)).toBeNull();
  });
});

describe('a running model check', () => {
  const progress = (count: number, message: string, models?: unknown): NotificationEvent =>
    ({
      type: 'Notification',
      request_id: 'model-check',
      message: {
        method: 'notifications/progress',
        params: {
          progressToken: 'models-1',
          progress: count,
          message,
          ...(models ? { _meta: { [CHECK_PROGRESS_META]: models } } : {}),
        },
      },
    }) as unknown as NotificationEvent;

  const running = (notifications?: NotificationEvent[]) =>
    render(
      <ToolCallWithResponse
        isCancelledMessage={false}
        toolRequest={request('models__change', {
          action: 'check',
          params: { targets: [{ provider: 'openai' }, { provider: 'versa_azure' }] },
        })}
        notifications={notifications}
        turnActive
        onOpenArtifact={vi.fn()}
      />
    );

  it('names the models it will check before the first line', () => {
    running();
    expect(screen.getByText('Checking 2 models')).toBeInTheDocument();
    expect(items()).toEqual([]);
  });

  it('says what runs as the row’s own line, over one line per model', () => {
    const { container } = running([
      progress(1, 'Checking 1 of 3: OpenAI, key', [
        { name: 'OpenAI', phase: 'running', doing: 'key' },
        { name: 'Versa API Azure', phase: 'queued' },
        { name: 'Ollama', phase: 'queued' },
      ]),
      progress(2, 'Checking 2 of 3: Versa API Azure, reply', [
        { name: 'OpenAI', phase: 'done', outcome: 'passed' },
        { name: 'Versa API Azure', phase: 'running', doing: 'reply' },
        { name: 'Ollama', phase: 'waiting', doing: 'waiting for the chat’s reply to finish' },
      ]),
    ]);
    expect(container.querySelector('.br-transcript-row-label')).toHaveTextContent(
      /^Checking 2 of 3: Versa API Azure, reply$/
    );
    expect(meta(container)).toBeNull();
    expect(items()).toEqual([
      'passed: OpenAI, PassedWorks',
      'running: Versa API Azure: reply',
      'running: Ollama: waiting for the chat’s reply to finish',
    ]);
    // The list stands in for the bar every other tool shows.
    expect(screen.queryByRole('progressbar')).toBeNull();
  });

  it('reads its models under the name the daemon sends them under', () => {
    const host = readFileSync(
      resolve(__dirname, '../../../../crates/biorouter/src/model_setup/tool_host.rs'),
      'utf8'
    );
    expect(host).toContain(`pub const CHECK_PROGRESS_META: &str = "${CHECK_PROGRESS_META}";`);
  });

  it('still says the line from a daemon that sends no list', () => {
    const { container } = running([progress(1, 'Checking OpenAI: reply')]);
    expect(container.querySelector('.br-transcript-row-label')).toHaveTextContent(
      'Checking OpenAI: reply'
    );
    expect(items()).toEqual([]);
  });
});

describe('a `models` call of the person’s own extension', () => {
  afterEach(() => {
    configured.list = [];
  });

  const theirs = { type: 'stdio', name: 'models', cmd: 'models-mcp', args: [], enabled: true };

  it('is drawn as any tool’s row when their extension holds the key', () => {
    configured.list = [theirs];
    const { container } = finished(job(OPENAI, VERSA));
    expect(screen.queryByText('Checked 2 models')).toBeNull();
    expect(items()).toEqual([]);
    expect(container.querySelector('.br-transcript-row-label')).not.toHaveTextContent(/^Checked/);
  });

  it('is drawn as any tool’s row when theirs is stored under the key with a name of its own', () => {
    // The daemon leaves Model setup out of the configuration whenever theirs holds the key.
    configured.list = [
      { type: 'platform', name: 'developer', description: '', enabled: true },
      { ...theirs, name: 'Lab model tools' },
    ];
    finished(job(OPENAI, VERSA));
    expect(screen.queryByText('Checked 2 models')).toBeNull();
    expect(items()).toEqual([]);
  });

  it('stays Model setup’s check while Model setup is the platform capability', () => {
    configured.list = [{ type: 'platform', name: 'models', description: '', enabled: true }];
    finished(job(OPENAI, VERSA));
    expect(screen.getByText('Checked 2 models')).toBeInTheDocument();
    expect(items()).toHaveLength(2);
  });
});

describe('a `models` call inside a script', () => {
  // A script never runs Model setup's tools, which run only from the agent loop, so a
  // `models__change` among a script's calls is an extension of the person's own.
  it('is drawn as any tool’s row, not as Model setup’s check', () => {
    const response = {
      type: 'toolResponse',
      id: 'model-check',
      toolResult: {
        status: 'success',
        value: {
          isError: false,
          content: [{ type: 'text', text: 'done' }],
          _meta: {
            'biorouter/tool-calls': [
              {
                tool: 'models__change',
                args: JSON.stringify({ action: 'check', params: { targets: ['a', 'b'] } }),
                status: 'ok',
              },
            ],
          },
        },
      },
    } as unknown as ToolResponseMessageContent;
    render(
      <ToolCallWithResponse
        isCancelledMessage={false}
        toolRequest={request('code_execution__execute_code', { action: 'run' })}
        toolResponse={response}
        onOpenArtifact={vi.fn()}
      />
    );
    fireEvent.click(screen.getAllByRole('button')[0]);
    expect(screen.queryByText(/Check(ing|ed) (2 models|models|a model)/)).toBeNull();
  });
});
