import { describe, expect, it } from 'vitest';
import { addressLine, displayHost, namesAHost } from './addressLine';

/**
 * The provider dialog's line for an address being typed. It must read an address the way the
 * daemon reads a saved one (`model_setup/destinations.rs`, `display_host` and `judge`), or the
 * dialog and the Models page row would name two different places for one key.
 */
describe('displayHost', () => {
  it.each([
    ['https://api.openai.com/v1', 'api.openai.com'],
    ['  https://proxy.example.org:8443/v1/  ', 'proxy.example.org:8443'],
    ['http://127.0.0.1:11434', '127.0.0.1:11434'],
    ['api.example.org/', 'api.example.org'],
    ['', ''],
  ])('reads %j as %j', (address, host) => {
    expect(displayHost(address)).toBe(host);
  });
});

describe('namesAHost', () => {
  it.each([
    ['OPENAI_HOST', true],
    ['AZURE_OPENAI_ENDPOINT', true],
    ['AWS_ENDPOINT_URL_BEDROCK_RUNTIME', true],
    ['openai_host', true],
    ['OPENAI_BASE_PATH', false],
    ['AWS_REGION', false],
    ['CLAUDE_CODE_COMMAND', false],
  ])('%s names a host: %s', (name, expected) => {
    expect(namesAHost(name)).toBe(expected);
  });
});

describe('addressLine', () => {
  const openai = { declaredDefault: 'https://api.openai.com', sendsKey: true };

  it('shows the default address with no warning while the field is empty or holds the default', () => {
    expect(addressLine({ ...openai, value: '' })).toEqual({ host: 'api.openai.com', note: null });
    expect(addressLine({ ...openai, value: ' https://api.openai.com ' })).toEqual({
      host: 'api.openai.com',
      note: null,
    });
  });

  it('warns, in the daemon’s words, once the address is not the default', () => {
    expect(addressLine({ ...openai, value: 'https://proxy.example.org/v1' })).toEqual({
      host: 'proxy.example.org',
      note: 'Sends your key to proxy.example.org, not api.openai.com.',
    });
  });

  it('shows a typed address with no warning when the provider declares no default', () => {
    expect(
      addressLine({ value: 'https://lab.example.edu', declaredDefault: null, sendsKey: true })
    ).toEqual({ host: 'lab.example.edu', note: null });
  });

  it('draws nothing for a provider that sends no key, or with no address at all', () => {
    expect(addressLine({ ...openai, value: 'https://x.example', sendsKey: false })).toEqual({
      host: null,
      note: null,
    });
    expect(addressLine({ value: '', declaredDefault: '', sendsKey: true })).toEqual({
      host: null,
      note: null,
    });
  });
});
