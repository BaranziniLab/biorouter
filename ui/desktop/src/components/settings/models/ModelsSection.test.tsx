import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import ModelsSection from './ModelsSection';
import { modelsDangerCopy, modelsPageLinkCopy } from './copy';
import { SETTINGS_SECTION_IDS } from '../settingsSections';

/**
 * Settings' Models tab after the Models page (models page design PR 2, decision 3): one row that
 * opens the page, and the danger zone. The default model rows, local models and speech models
 * moved to `/models` (`components/models/`), and their tests with them.
 */

vi.mock('../reset_provider/ResetProviderSection', () => ({
  default: () => <div>RESET-PROVIDER</div>,
}));

describe('ModelsSection', () => {
  it('holds the link to the Models page, then the danger zone, and nothing that moved', () => {
    const { container } = render(<ModelsSection setView={vi.fn()} />);

    const sections = [...container.querySelectorAll('#models > section')];
    expect(sections).toHaveLength(2);
    expect(
      within(sections[0] as HTMLElement).getByRole('heading', { name: modelsPageLinkCopy.section })
    ).toBeInTheDocument();
    expect(sections[1].id).toBe(SETTINGS_SECTION_IDS.modelsDangerZone);
    expect(
      within(sections[1] as HTMLElement).getByRole('heading', { name: modelsDangerCopy.section })
    ).toBeInTheDocument();
    expect(screen.getByText('RESET-PROVIDER')).toBeInTheDocument();

    for (const moved of [
      SETTINGS_SECTION_IDS.defaultModel,
      SETTINGS_SECTION_IDS.localModels,
      SETTINGS_SECTION_IDS.dictation,
    ]) {
      expect(container.querySelector(`#${moved}`)).toBeNull();
    }
  });

  it('says the models have their own page, and Open Models goes there', async () => {
    const user = userEvent.setup();
    const setView = vi.fn();
    render(<ModelsSection setView={setView} />);

    expect(screen.getByText(modelsPageLinkCopy.row)).toBeInTheDocument();
    const open = screen.getByRole('button', { name: modelsPageLinkCopy.openName });
    expect(open).toHaveTextContent(modelsPageLinkCopy.open);
    await user.click(open);
    expect(setView).toHaveBeenCalledWith('models');
  });
});
