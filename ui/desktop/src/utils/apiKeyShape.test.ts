import { describe, expect, it } from 'vitest';
import { apiKeyShapeIn } from './apiKeyShape';

// Built, never literal: a repository scanner would flag a key-shaped literal.
const tail = (length: number, char = 'a') => char.repeat(length);

describe('apiKeyShapeIn', () => {
  it('finds each known shape anywhere in a message', () => {
    expect(apiKeyShapeIn(`my key is sk-ant-${tail(30)} thanks`)).toBe('Anthropic');
    expect(apiKeyShapeIn(`sk-proj-${tail(40)}`)).toBe('OpenAI');
    expect(apiKeyShapeIn(`sk-${tail(40)}`)).toBe('OpenAI');
    expect(apiKeyShapeIn(`AIza${tail(35)}`)).toBe('Google');
    expect(apiKeyShapeIn(`gsk_${tail(40)}`)).toBe('Groq');
    expect(apiKeyShapeIn(`xai-${tail(40)}`)).toBe('xAI');
    expect(apiKeyShapeIn(`AKIA${tail(16, 'B')}`)).toBe('AWS');
  });

  it('finds a typed Hugging Face or GitHub token', () => {
    expect(apiKeyShapeIn(`use hf_${tail(34)} to download`)).toBe('Hugging Face');
    for (const prefix of ['ghp_', 'gho_', 'ghu_', 'ghs_', 'ghr_']) {
      expect(apiKeyShapeIn(`token ${prefix}${tail(36)}`), prefix).toBe('GitHub');
    }
    expect(apiKeyShapeIn(`github_pat_${tail(22)}_${tail(59)}`)).toBe('GitHub');
  });

  it('leaves words that start like a Hugging Face or GitHub token alone', () => {
    for (const text of [
      'call hf_hub_download for the weights',
      'the hf_ prefix marks a Hugging Face token',
      `hf_${tail(29)}`,
      'ghp_ is how a GitHub token starts',
      `ghp_${tail(35)}`,
      'github_pat_ is the fine-grained prefix',
      `github_pat_${tail(21)}`,
      `xhf_${tail(34)}`,
    ]) {
      expect(apiKeyShapeIn(text), text).toBeNull();
    }
  });

  it('leaves ordinary text alone', () => {
    for (const text of [
      'set up Versa for me',
      'the sk- prefix is what OpenAI uses',
      'ask-the-person is a phrase',
      'AKIA is how AWS key ids start',
      `risk-${tail(30)}`,
      '',
    ]) {
      expect(apiKeyShapeIn(text), text).toBeNull();
    }
  });
});
