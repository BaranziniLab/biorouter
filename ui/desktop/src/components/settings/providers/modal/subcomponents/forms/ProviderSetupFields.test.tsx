import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { useState } from 'react';
import {
  ProviderSetupFields,
  fieldDefault,
  fieldPlace,
  fieldPlaceholder,
  splitSetupFields,
} from './ProviderSetupFields';

type Key = {
  name: string;
  required: boolean;
  default?: string | null;
  place?: 'main' | 'advanced' | 'hidden' | null;
  placeholder?: string | null;
};

const versaAzure: Key[] = [
  { name: 'VERSA_AZURE_API_KEY', required: true, place: 'main' },
  { name: 'VERSA_AZURE_DEPLOYMENT_NAME', required: false, place: 'hidden' },
  {
    name: 'VERSA_AZURE_ENDPOINT',
    required: false,
    default: 'https://unified-api.ucsf.edu/general',
    place: 'advanced',
  },
  {
    name: 'VERSA_AZURE_API_VERSION',
    required: false,
    default: '2025-01-01-preview',
    place: 'advanced',
  },
];

function Harness({ keys }: { keys: Key[] }) {
  const [open, setOpen] = useState(false);
  return (
    <ProviderSetupFields
      keys={keys}
      fieldName={(key) => key.name}
      advancedOpen={open}
      onAdvancedOpenChange={setOpen}
      renderField={(key) => (
        <label>
          {key.name}
          <input
            aria-label={key.name}
            defaultValue={fieldDefault(key) ?? ''}
            placeholder={fieldPlaceholder(key) ?? undefined}
          />
        </label>
      )}
    />
  );
}

describe('ProviderSetupFields', () => {
  it('puts the key above, the defaults behind Advanced prefilled, and no hidden field', () => {
    render(<Harness keys={versaAzure} />);
    expect(screen.getByLabelText('VERSA_AZURE_API_KEY')).toBeInTheDocument();
    expect(screen.queryByLabelText('VERSA_AZURE_ENDPOINT')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /Advanced/i }));
    expect(screen.getByLabelText('VERSA_AZURE_ENDPOINT')).toHaveValue(
      'https://unified-api.ucsf.edu/general'
    );
    expect(screen.getByLabelText('VERSA_AZURE_API_VERSION')).toHaveValue('2025-01-01-preview');
    expect(screen.queryByLabelText('VERSA_AZURE_DEPLOYMENT_NAME')).not.toBeInTheDocument();
  });

  it('shows every field open when nothing is above the fold, as AWS Bedrock is', () => {
    const bedrock: Key[] = [
      { name: 'AWS_PROFILE', required: true, default: 'default', place: 'advanced' },
      { name: 'AWS_REGION', required: true, default: 'us-west-2', place: 'advanced' },
    ];
    expect(splitSetupFields(bedrock)).toEqual({ main: bedrock, advanced: [] });
    render(<Harness keys={bedrock} />);
    expect(screen.getByLabelText('AWS_REGION')).toHaveValue('us-west-2');
    expect(screen.queryByRole('button', { name: /Advanced/i })).not.toBeInTheDocument();
  });

  it('places a key the daemon did not place by the fold the form always had', () => {
    expect(fieldPlace({ name: 'A', required: true })).toBe('main');
    expect(fieldPlace({ name: 'B', required: false, default: 'x' })).toBe('advanced');
    // P-7: a required key with a default the daemon places under Advanced stays there.
    expect(fieldPlace({ name: 'C', required: true, default: 'x', place: 'advanced' })).toBe(
      'advanced'
    );
  });

  it('shows a placeholder as a hint and never as a value', () => {
    render(
      <Harness
        keys={[
          {
            name: 'AZURE_OPENAI_ENDPOINT',
            required: true,
            placeholder: 'https://<your-resource>.openai.azure.com',
            place: 'main',
          },
        ]}
      />
    );
    const endpoint = screen.getByLabelText('AZURE_OPENAI_ENDPOINT');
    expect(endpoint).toHaveValue('');
    expect(endpoint).toHaveAttribute('placeholder', 'https://<your-resource>.openai.azure.com');
  });
});

/**
 * The renderer keeps no table of setup defaults or placeholders: the daemon's list
 * (`providers/setup_fields.rs`) is the one source, so the first setup and a second account cannot
 * ask differently. These were the three copies it replaced.
 */
describe('the renderer keeps no copy of the setup fields', () => {
  const SRC = join(__dirname, '../../../../../../');
  const files = (dir: string): string[] =>
    readdirSync(dir).flatMap((entry) => {
      const path = join(dir, entry);
      if (statSync(path).isDirectory()) return entry === 'api' ? [] : files(path);
      return /\.(ts|tsx)$/.test(entry) && !/\.test\.tsx?$/.test(entry) ? [path] : [];
    });

  it('has no PROVIDER_KEY_DEFAULTS, PROVIDER_KEY_PLACEHOLDERS or Versa default tables', () => {
    const sources = files(SRC);
    expect(sources.length).toBeGreaterThan(100);
    const found = sources.flatMap((path) => {
      const text = readFileSync(path, 'utf8');
      return [
        'PROVIDER_KEY_DEFAULTS',
        'PROVIDER_KEY_PLACEHOLDERS',
        'VERSA_AZURE_DEFAULTS',
        'VERSA_BEDROCK_DEFAULTS',
      ]
        .filter((name) => text.includes(name))
        .map((name) => `${relative(SRC, path)}: ${name}`);
    });
    expect(found).toEqual([]);
  });
});
