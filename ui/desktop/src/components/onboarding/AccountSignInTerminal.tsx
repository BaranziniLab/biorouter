import { useEffect, useRef, useState } from 'react';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import { useResolvedTheme, useThemeFamily } from '../../contexts/ThemeContext';
import { GENERATED_THEMES } from '../../styles/themes.generated';
import { terminalLineHeight } from '../../utils/terminalLineHeight';
import { accountSignInCopy } from './copy';

/** The app's code role: 12px on its own line height, as the in-app terminal sets it. */
const FONT_SIZE = 12;

function fontFamily(): string {
  try {
    const stack = getComputedStyle(document.documentElement).getPropertyValue('--font-mono').trim();
    if (stack) return stack;
  } catch {
    // No stylesheet to read: the platform's monospace.
  }
  return 'monospace';
}

/**
 * The pane a Claude Code or Codex account signs in through: a terminal whose program is
 * `biorouter models profile login <account>`, started by main with no shell (`terminal:sign-in`).
 * Only the account id crosses to main; main builds the command from its own bundled CLI.
 *
 * The program's output stays on screen after it exits, so the person can read how it ended. The
 * pane is ended by unmounting (the dialog's Close), never by the program's exit alone.
 */
export default function AccountSignInTerminal({
  account,
  onLine,
  onExit,
}: {
  account: string;
  /** Main's display line for the argv it started. */
  onLine?: (line: string) => void;
  onExit?: (exitCode: number | null) => void;
}) {
  const container = useRef<HTMLDivElement>(null);
  const [error, setError] = useState('');
  const family = useThemeFamily();
  const mode = useResolvedTheme();
  const palette = GENERATED_THEMES[family][mode];
  const paletteRef = useRef(palette.terminal);
  const terminalRef = useRef<Terminal | null>(null);
  const callbacks = useRef({ onLine, onExit });
  useEffect(() => {
    callbacks.current = { onLine, onExit };
  }, [onLine, onExit]);
  useEffect(() => {
    paletteRef.current = palette.terminal;
    if (terminalRef.current) terminalRef.current.options.theme = palette.terminal;
  }, [palette.terminal]);

  useEffect(() => {
    if (!container.current) return;
    // One reading of the bridge for the pane's whole life, so its cleanup never reads a window
    // that has since lost it.
    const api = window.electron;
    const start = api?.startAccountSignIn;
    if (typeof start !== 'function') {
      setError(accountSignInCopy.runItYourself);
      return;
    }
    setError('');
    const terminal = new Terminal({
      cols: 80,
      rows: 14,
      scrollback: 500,
      screenReaderMode: true,
      fontFamily: fontFamily(),
      fontSize: FONT_SIZE,
      lineHeight: terminalLineHeight(fontFamily(), FONT_SIZE),
      theme: paletteRef.current,
    });
    terminalRef.current = terminal;
    const fit = new FitAddon();
    terminal.loadAddon(fit);
    terminal.open(container.current);
    fit.fit();
    let sessionId = '';
    let cancelled = false;
    const early: { sessionId: string; data: string }[] = [];
    const earlyExits: { sessionId: string; exitCode: number | null }[] = [];
    const observer = new ResizeObserver(() => {
      fit.fit();
      if (sessionId)
        void api.resizeTerminalSession(sessionId, terminal.cols, terminal.rows).catch(() => {});
    });
    observer.observe(container.current);
    const removeData = api.onTerminalData((event) => {
      if (cancelled) return;
      if (event.sessionId === sessionId) terminal.write(event.data);
      else if (!sessionId && early.length < 30) early.push(event);
    });
    const removeExit = api.onTerminalExit((event) => {
      if (cancelled) return;
      if (event.sessionId === sessionId) callbacks.current.onExit?.(event.exitCode);
      else if (!sessionId && earlyExits.length < 30) earlyExits.push(event);
    });
    const input = terminal.onData((data) => {
      if (sessionId) void api.writeTerminalSession(sessionId, data).catch(() => {});
    });
    void (async () => {
      const result = await start(account, { cols: terminal.cols, rows: terminal.rows });
      if (!result.success) {
        if (!cancelled) setError(result.error);
        return;
      }
      sessionId = result.sessionId;
      if (cancelled) {
        await api.disposeTerminalSession(sessionId);
        return;
      }
      callbacks.current.onLine?.(result.line);
      early
        .filter((event) => event.sessionId === sessionId)
        .forEach((event) => terminal.write(event.data));
      early.length = 0;
      const exited = earlyExits.find((event) => event.sessionId === sessionId);
      earlyExits.length = 0;
      if (exited) {
        callbacks.current.onExit?.(exited.exitCode);
        return;
      }
      terminal.focus();
    })().catch((failure: Error) => {
      if (!cancelled) setError(failure.message);
    });
    return () => {
      cancelled = true;
      removeData();
      removeExit();
      input.dispose();
      observer.disconnect();
      terminal.dispose();
      terminalRef.current = null;
      if (sessionId) void api.disposeTerminalSession(sessionId).catch(() => {});
    };
  }, [account]);

  return (
    <div className="space-y-2">
      <div
        ref={container}
        className="overflow-hidden rounded-md p-2"
        data-testid="account-sign-in-terminal"
        data-terminal-ground={palette.terminalGround}
        style={{ background: `var(${palette.terminalGround})`, minHeight: 240 }}
      />
      {error ? (
        <p role="alert" className="text-supporting text-text-muted">
          {error}
        </p>
      ) : null}
    </div>
  );
}
