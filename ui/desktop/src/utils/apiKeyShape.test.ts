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
