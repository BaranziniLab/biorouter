import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { settingsLimitsCopy as copy } from '../../usage/copy';
import { USAGE_LIMITS_CHANGED_EVENT } from '../../usage/usageLimits';
import {
  configuredLimitReading,
  limitsUpdate,
  UsageLimitsRows,
  type ConfiguredLimits,
} from './UsageLimitsRows';

/**
 * Settings > Advanced > Usage's Limits group (owner requirement 3): the monthly limit and the default
 * limit per chat, "No limit" until set, in dollars (first, for a priced model) or tokens, whether
 * or not Show costs is on, saved through `PUT /usage/limits` with the person's proof. The monthly
 * row also says what the month used against its limit and whether it is near or reached.
 */
const mocks = vi.hoisted(() => ({
  put: vi.fn(),
  headers: vi.fn(async () => ({ 'X-User-Action': 'proof' })),
  browser: false,
}));
vi.mock('../../../api', () => ({ putUsageLimits: mocks.put }));
vi.mock('../../../utils/userAction', () => ({ userActionHeaders: mocks.headers }));
vi.mock('../../../utils/surface', () => ({ isBrowserSurface: () => mocks.browser }));

const NONE: ConfiguredLimits = {
  monthlyTokenLimit: null,
  monthlyDollarLimit: null,
  defaultSessionTokenLimit: null,
  defaultSessionDollarLimit: null,
};

beforeEach(() => {
  mocks.browser = false;
  mocks.put.mockReset();
  mocks.headers.mockClear();
});

const row = (which: 'monthly' | 'defaultPerChat') => screen.getByTestId(`usage-limit-row-${which}`);

describe('the Limits group', () => {
  it('lists both limits as No limit by default, under a Limits heading', () => {
    render(<UsageLimitsRows limits={NONE} showCosts onSaved={vi.fn()} />);
    expect(screen.getByRole('heading', { name: copy.groupTitle })).toBeInTheDocument();
    expect(row('monthly')).toHaveTextContent(copy.monthly);
    expect(row('monthly')).toHaveTextContent(copy.noLimit);
    expect(row('defaultPerChat')).toHaveTextContent(copy.defaultPerChat);
    expect(row('defaultPerChat')).toHaveTextContent(copy.noLimit);
  });

  it('shows the stored values, a sub-cent limit as stored, and the limit with Show costs off', () => {
    const limits = { ...NONE, monthlyDollarLimit: 50, defaultSessionDollarLimit: 0.013 };
    const { rerender } = render(<UsageLimitsRows limits={limits} showCosts onSaved={vi.fn()} />);
    expect(row('monthly')).toHaveTextContent('$50.00');
    expect(row('defaultPerChat')).toHaveTextContent('$0.013');
    rerender(<UsageLimitsRows limits={limits} showCosts={false} onSaved={vi.fn()} />);
    expect(row('monthly')).toHaveTextContent('$50.00');
  });

  it('shows the monthly limit\u2019s progress, near and reached', () => {
    const limits = { ...NONE, monthlyDollarLimit: 4.02 };
    const progress = { usedTokens: 7_700_000, usedUsd: 4.01, reached: false, near: true };
    const { rerender } = render(
      <UsageLimitsRows limits={limits} showCosts monthProgress={progress} onSaved={vi.fn()} />
    );
    const line = screen.getByTestId('usage-limit-progress-monthly');
    expect(line).toHaveTextContent(copy.monthUsed('$4.01', '$4.02'));
    expect(line).toHaveTextContent(copy.monthNear);
    expect(line).toHaveAttribute('data-limit-state', 'warn');

    rerender(
      <UsageLimitsRows
        limits={limits}
        showCosts
        monthProgress={{ ...progress, usedUsd: 4.03, reached: true, near: false }}
        onSaved={vi.fn()}
      />
    );
    expect(screen.getByTestId('usage-limit-progress-monthly')).toHaveTextContent(copy.monthReached);
    expect(screen.getByTestId('usage-limit-progress-monthly')).toHaveAttribute(
      'data-limit-state',
      'paused'
    );

    // Show costs off hides the month's dollar spend, never the state.
    rerender(
      <UsageLimitsRows
        limits={limits}
        showCosts={false}
        monthProgress={{ ...progress, reached: true, near: false }}
        onSaved={vi.fn()}
      />
    );
    const hidden = screen.getByTestId('usage-limit-progress-monthly');
    expect(hidden).not.toHaveTextContent('$4.01');
    expect(hidden).toHaveTextContent(copy.monthReached);
  });

  it('is pending, with Change waiting, while the first read runs', () => {
    render(<UsageLimitsRows limits={null} showCosts onSaved={vi.fn()} />);
    expect(row('monthly')).toHaveTextContent(copy.pending);
    expect(
      within(row('monthly')).getByRole('button', { name: copy.changeName(copy.monthly) })
    ).toBeDisabled();
  });

  it('saves a monthly dollar limit with the proof, hands the stored limits back and tells the composers', async () => {
    const user = userEvent.setup();
    const onSaved = vi.fn();
    const heard = vi.fn();
    window.addEventListener(USAGE_LIMITS_CHANGED_EVENT, heard);
    mocks.put.mockResolvedValue({ data: { monthlyDollarLimit: 50, monthlyTokenLimit: null } });
    render(<UsageLimitsRows limits={NONE} showCosts onSaved={onSaved} />);
    await user.click(screen.getByRole('button', { name: copy.changeName(copy.monthly) }));
    const field = screen.getByLabelText(copy.amountLabel(copy.monthly));
    await waitFor(() => expect(field).toHaveFocus());
    expect(screen.getByRole('radio', { name: copy.dollars })).toBeChecked();
    await user.type(field, '50{Enter}');
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    window.removeEventListener(USAGE_LIMITS_CHANGED_EVENT, heard);
    expect(mocks.put).toHaveBeenCalledWith(
      expect.objectContaining({
        headers: { 'X-User-Action': 'proof' },
        body: { monthlyDollarLimit: 50, monthlyTokenLimit: null },
      })
    );
    expect(onSaved).toHaveBeenCalledWith({ ...NONE, monthlyDollarLimit: 50 });
    expect(heard).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('usage-limit-editor-monthly')).toBeNull();
  });

  it('saves a default per-chat token limit, and removes one with No limit', async () => {
    const user = userEvent.setup();
    mocks.put.mockResolvedValue({ data: {} });
    render(<UsageLimitsRows limits={NONE} showCosts onSaved={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: copy.changeName(copy.defaultPerChat) }));
    await user.click(screen.getByRole('radio', { name: copy.tokens }));
    await user.type(screen.getByLabelText(copy.amountLabel(copy.defaultPerChat)), '500k');
    await user.click(screen.getByRole('button', { name: copy.save }));
    await waitFor(() =>
      expect(mocks.put).toHaveBeenLastCalledWith(
        expect.objectContaining({
          body: { defaultSessionTokenLimit: 500_000, defaultSessionDollarLimit: null },
        })
      )
    );

    await user.click(screen.getByRole('button', { name: copy.changeName(copy.defaultPerChat) }));
    await user.click(
      screen.getByRole('button', { name: copy.removeLimitName(copy.defaultPerChat) })
    );
    await waitFor(() =>
      expect(mocks.put).toHaveBeenLastCalledWith(
        expect.objectContaining({
          body: { defaultSessionTokenLimit: null, defaultSessionDollarLimit: null },
        })
      )
    );
  });

  it('offers dollars first with Show costs off, keeps a sub-cent amount, and refuses more decimals', async () => {
    const user = userEvent.setup();
    mocks.put.mockResolvedValue({ data: { defaultSessionDollarLimit: 0.013 } });
    render(<UsageLimitsRows limits={NONE} showCosts={false} onSaved={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: copy.changeName(copy.defaultPerChat) }));
    expect(screen.getByRole('radio', { name: copy.dollars })).toBeChecked();
    const field = screen.getByLabelText(copy.amountLabel(copy.defaultPerChat));
    // The field's name says its unit.
    expect(field).toHaveAccessibleName(copy.amountName(copy.defaultPerChat, copy.dollars));
    await user.type(field, 'zero{Enter}');
    expect(screen.getByRole('alert')).toHaveTextContent(copy.invalidUsd);
    await user.clear(field);
    await user.type(field, '0.01255{Enter}');
    expect(screen.getByRole('alert')).toHaveTextContent(copy.invalidUsdPrecision);
    expect(mocks.put).not.toHaveBeenCalled();
    await user.clear(field);
    await user.type(field, '0.013{Enter}');
    await waitFor(() =>
      expect(mocks.put).toHaveBeenCalledWith(
        expect.objectContaining({
          body: { defaultSessionDollarLimit: 0.013, defaultSessionTokenLimit: null },
        })
      )
    );
  });

  it('starts in tokens for an unpriced model, and says why a dollar limit cannot stop it', async () => {
    const user = userEvent.setup();
    render(<UsageLimitsRows limits={NONE} showCosts priced={false} onSaved={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: copy.changeName(copy.monthly) }));
    expect(screen.getByRole('radio', { name: copy.tokens })).toBeChecked();
    expect(screen.queryByTestId('usage-limit-monthly-unpriced')).toBeNull();
    await user.click(screen.getByRole('radio', { name: copy.dollars }));
    expect(screen.getByTestId('usage-limit-monthly-unpriced')).toHaveTextContent(
      copy.unpricedDollar
    );
  });

  it('says a refused write could not be tied to a person, and keeps the editor open', async () => {
    const user = userEvent.setup();
    mocks.put.mockResolvedValue({ data: undefined, response: { status: 403 } });
    render(<UsageLimitsRows limits={NONE} showCosts onSaved={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: copy.changeName(copy.monthly) }));
    await user.type(screen.getByLabelText(copy.amountLabel(copy.monthly)), '5{Enter}');
    expect(await screen.findByRole('alert')).toHaveTextContent(copy.needUser);
    expect(screen.getByTestId('usage-limit-editor-monthly')).toBeInTheDocument();
  });

  it('cancels with Escape and hands focus back to Change', async () => {
    const user = userEvent.setup();
    render(<UsageLimitsRows limits={NONE} showCosts onSaved={vi.fn()} />);
    const change = screen.getByRole('button', { name: copy.changeName(copy.monthly) });
    await user.click(change);
    await waitFor(() =>
      expect(screen.getByLabelText(copy.amountLabel(copy.monthly))).toHaveFocus()
    );
    await user.keyboard('{Escape}');
    expect(screen.queryByTestId('usage-limit-editor-monthly')).toBeNull();
    await waitFor(() => expect(change).toHaveFocus());
  });

  it('says where to change the limits in a browser, with nothing to press', () => {
    mocks.browser = true;
    render(<UsageLimitsRows limits={NONE} showCosts onSaved={vi.fn()} />);
    expect(row('monthly')).toHaveTextContent(copy.browserNote);
    expect(
      within(row('monthly')).getByRole('button', { name: copy.changeName(copy.monthly) })
    ).toBeDisabled();
  });
});

describe('a row’s write', () => {
  it('clears the other unit', () => {
    expect(limitsUpdate('monthly', { unit: 'usd', value: 5 })).toEqual({
      monthlyDollarLimit: 5,
      monthlyTokenLimit: null,
    });
    expect(limitsUpdate('monthly', { unit: 'tokens', value: 9 })).toEqual({
      monthlyTokenLimit: 9,
      monthlyDollarLimit: null,
    });
    expect(limitsUpdate('defaultPerChat', { unit: 'tokens', value: 9 })).toEqual({
      defaultSessionTokenLimit: 9,
      defaultSessionDollarLimit: null,
    });
    expect(limitsUpdate('defaultPerChat', null)).toEqual({
      defaultSessionTokenLimit: null,
      defaultSessionDollarLimit: null,
    });
  });

  it('reads a stored 0 as no limit, as the daemon does', () => {
    expect(configuredLimitReading({ ...NONE, monthlyTokenLimit: 0 }, 'monthly')).toBe(copy.noLimit);
    expect(
      configuredLimitReading(
        { ...NONE, monthlyTokenLimit: 1_000, monthlyDollarLimit: 2 },
        'monthly'
      )
    ).toBe('$2.00 · 1,000 tokens');
  });
});
