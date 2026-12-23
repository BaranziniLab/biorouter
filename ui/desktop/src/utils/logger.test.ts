import { afterEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
  appendFileSync: vi.fn(),
  getFile: vi.fn(() => ({ path: '/tmp/biorouter-test-main.log' })),
  logError: vi.fn(),
  startCatching: vi.fn(),
}));

vi.mock('electron', () => ({
  app: {
    getPath: () => '/tmp/biorouter-test-user-data',
    isPackaged: false,
  },
}));

vi.mock('electron-log', () => ({
  default: {
    error: mocks.logError,
    transports: {
      file: {
        getFile: mocks.getFile,
        resolvePathFn: undefined,
        level: undefined,
        sync: true,
      },
      console: { level: undefined },
    },
    errorHandler: { startCatching: mocks.startCatching },
  },
}));

vi.mock('node:fs', async (importOriginal) => {
  const actual = await importOriginal<typeof import('node:fs')>();
  const mocked = { ...actual, appendFileSync: mocks.appendFileSync };
  return { ...mocked, default: mocked };
});

import log, { logStartupFailure } from './logger';

/** What the module told electron-log to do with a crash, read before a test clears the mock. */
const catching = mocks.startCatching.mock.calls[0]?.[0];

afterEach(() => {
  vi.restoreAllMocks();
  mocks.appendFileSync.mockReset();
  mocks.getFile.mockClear();
  mocks.startCatching.mockClear();
});

describe('a crash', () => {
  it('writes its kind and its place, and stops the line that would print its words', () => {
    const error = new TypeError('patient 4711');

    expect(catching.onError({ error, errorName: 'Unhandled' })).toBe(false);

    expect(mocks.logError).toHaveBeenCalledOnce();
    const line = mocks.logError.mock.calls[0].join(' ');
    expect(line).toMatch(/^Unhandled: TypeError\n {4}at /);
    expect(line).not.toContain('4711');
  });
});

describe('logStartupFailure', () => {
  it('writes one synchronous fatal record to the configured logger path', () => {
    const error = new Error('window creation failed');

    logStartupFailure(error);

    expect(mocks.getFile).toHaveBeenCalledOnce();
    expect(mocks.appendFileSync).toHaveBeenCalledOnce();
    expect(mocks.appendFileSync).toHaveBeenCalledWith(
      '/tmp/biorouter-test-main.log',
      expect.stringContaining('[Main] Fatal error during startup: Error\n    at '),
      'utf8'
    );
    // Where it failed, never its words: the dialog shows those.
    expect(mocks.appendFileSync.mock.calls[0][1]).toContain('logger.test.ts');
    expect(mocks.appendFileSync.mock.calls[0][1]).not.toContain('window creation failed');
    expect(mocks.appendFileSync.mock.calls[0][1]).toMatch(/\n$/);
  });

  it('swallows path and write failures so startup can still show its dialog', () => {
    const error = new Error('startup failed');
    mocks.getFile.mockImplementation(() => {
      throw new Error('path unavailable');
    });

    expect(() => logStartupFailure(error)).not.toThrow();
    expect(mocks.appendFileSync).not.toHaveBeenCalled();

    mocks.getFile.mockImplementation(() => ({ path: '/tmp/biorouter-test-main.log' }));
    mocks.appendFileSync.mockImplementation(() => {
      throw new Error('disk full');
    });

    expect(() => logStartupFailure(error)).not.toThrow();
  });

  it('keeps ordinary logger writes asynchronous', () => {
    expect(log.transports.file.sync).toBe(false);
  });
});
