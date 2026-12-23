import React from 'react';
import { Button } from './ui/button';
import { Disclosure } from './ui/disclosure';
import { AlertTriangle } from './icons/app-icons';
import { errorMessage } from '../utils/conversionUtils';
import { errorKind, errorTrace, withoutQuery } from '../utils/logText';

// Capture unhandled promise rejections
window.addEventListener('unhandledrejection', (event) => {
  window.electron?.logInfo?.(`[UNHANDLED REJECTION] ${errorTrace(event.reason)}`);
});

// Capture global errors
window.addEventListener('error', (event) => {
  window.electron?.logInfo?.(
    `[GLOBAL ERROR] ${errorKind(event.error)} at ${withoutQuery(event.filename)}:${event.lineno}:${event.colno}`
  );
});

/** The disclosure that holds the whole error, under its first line. */
export const ERROR_DETAILS_LABEL = 'Show error details';

/**
 * The error in two layers (owner, 2026-11-13): its first line stays in view, as an error that just
 * happened should, and the whole text folds behind "Show error details" when there is more than
 * that line (another line, or a first line long enough to be clamped).
 */
export function errorLayers(error: string): { line: string; more: boolean } {
  const line = error.split('\n')[0].trim() || error.trim();
  return { line, more: error.trim() !== line || line.length > 200 };
}

export function ErrorUI({ error }: { error: string }) {
  const { line, more } = errorLayers(error);
  const version = window.appConfig?.get('BIOROUTER_VERSION');
  const handleReload = () => {
    window.electron.reloadApp();
  };

  return (
    <div className="fixed inset-0 overflow-auto bg-background-canvas text-text-default">
      <div className="mx-auto flex min-h-full w-full max-w-[600px] flex-col items-start justify-center gap-4 p-6">
        <div>
          <h1 className="flex items-center gap-2 text-band">
            <AlertTriangle className="size-5 shrink-0 text-text-danger" aria-hidden="true" />
            Something went wrong
          </h1>
          {version !== undefined && (
            <p className="mt-1 text-secondary text-text-muted">Biorouter v{String(version)}</p>
          )}
        </div>

        <p
          data-testid="error-first-line"
          className="w-full line-clamp-3 rounded-container border border-transparent bg-background-fill p-3 font-mono text-code [overflow-wrap:anywhere]"
        >
          {line}
        </p>

        {more ? (
          <Disclosure label={ERROR_DETAILS_LABEL} className="w-full text-left">
            <pre className="max-h-32 w-full overflow-auto whitespace-pre-wrap rounded-container border border-transparent bg-background-fill p-3 font-mono text-code [overflow-wrap:anywhere]">
              {error}
            </pre>
          </Disclosure>
        ) : null}

        <Button onClick={handleReload}>Reload</Button>
      </div>
    </div>
  );
}

export class ErrorBoundary extends React.Component<
  { children: React.ReactNode },
  { error: Error | null; hasError: boolean }
> {
  constructor(props: { children: React.ReactNode }) {
    super(props);
    this.state = { hasError: false, error: null };
  }

  static getDerivedStateFromError(error: Error) {
    return { hasError: true, error };
  }

  componentDidCatch(error: Error, errorInfo: React.ErrorInfo) {
    // Send error to main process
    window.electron?.logInfo?.(
      `[ERROR] ${errorKind(error)}\n${withoutQuery(errorInfo.componentStack ?? '')}`
    );
  }

  render() {
    if (this.state.hasError) {
      return <ErrorUI error={errorMessage(this.state.error || 'Unknown error')} />;
    }
    return this.props.children;
  }
}
