import { useEffect, useRef, useState, type RefObject } from 'react';
import { hasSelectedText } from '../../utils/previewTextSelection';
import { MAX_QUOTE_CHARS, type QuoteSource } from '../../utils/quotedText';
import { sanitizeArtifactTitle } from '../../utils/untrustedText';
import { ModalShell } from '../ModalShell';
import {
  attachSelectedText,
  QuotedTextSelection,
  textSelectedInside,
  useTextSelection,
  type SelectionSnapshot,
} from '../QuotedTextSelection';
import DelimitedTable from '../artifacts/DelimitedTable';
import { parseDelimitedTable } from '../artifacts/artifactUtils';
import { Button } from '../ui/button';
import './quoteFile.css';

const ACCEPT = '.txt,.md,.log,.csv,.tsv';
const MAX_BYTES = 1024 * 1024;
const MAX_ROWS = 500;
const INACTIVE = '[data-active-group="false"],[hidden],[inert]';
const UTF8_ERROR = 'Choose a plain UTF-8 text file without binary data.';

type Preview = { text: string; rows?: string[][] } | { error: string };

type Props = {
  inputRef: RefObject<HTMLInputElement | null>;
  triggerRef: RefObject<HTMLButtonElement | null>;
  composerRef: RefObject<HTMLTextAreaElement | null>;
  sessionId: string | null;
  scope?: string;
};

function readTable(text: string, delimiter: string) {
  // A small file of separators can expand into a million cells. Fall back
  // to the literal file when a bounded rectangular preview is impractical.
  let separators = 0;
  for (const char of text) {
    if ((char === delimiter || char === '\n' || char === '\r') && ++separators > 50000) return;
  }
  const rows = parseDelimitedTable(text, delimiter);
  const width = rows[0]?.length;
  if (!width || width > 64 || rows.length < 2 || !rows.every((row) => row.length === width)) return;
  return rows;
}

function decode(buffer: ArrayBuffer, extension: string): Preview {
  if (buffer.byteLength > MAX_BYTES) return { error: 'Choose a file of 1 MiB or smaller.' };
  let text: string;
  try {
    text = new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array(buffer));
  } catch {
    return { error: UTF8_ERROR };
  }
  for (let i = 0; i < text.length; i++) {
    const n = text.charCodeAt(i);
    if ((n < 32 && n !== 9 && n !== 10 && n !== 13) || (n >= 127 && n < 160)) {
      return { error: UTF8_ERROR };
    }
  }
  if (!text.trim()) return { error: 'This file has no text to select.' };
  if (extension === '.csv' || extension === '.tsv') {
    return { text, rows: readTable(text, extension === '.csv' ? ',' : '\t') };
  }
  return { text };
}

function usePreview(file: File) {
  const [preview, setPreview] = useState<Preview>();
  useEffect(() => {
    const extension = file.name.slice(file.name.lastIndexOf('.')).toLowerCase();
    if (!ACCEPT.split(',').includes(extension)) {
      setPreview({ error: 'Choose a .txt, .md, .log, .csv or .tsv file.' });
      return;
    }
    if (file.size > MAX_BYTES) {
      setPreview({ error: 'Choose a file of 1 MiB or smaller.' });
      return;
    }
    const reader = new FileReader();
    reader.onload = () => setPreview(decode(reader.result as ArrayBuffer, extension));
    reader.onerror = () => setPreview({ error: 'Could not read this file. Choose it again.' });
    reader.readAsArrayBuffer(file);
    return () => {
      reader.onload = reader.onerror = null;
      reader.abort();
    };
  }, [file]);
  return preview;
}

// The picker belongs to one mounted composer. Switching tabs or creating
// the session changes its key, disposing the read and the local preview.
export function QuoteFileInput({ inputRef, ...props }: Props) {
  const [file, setFile] = useState<File>();
  return (
    <>
      <input
        type="file"
        ref={inputRef}
        hidden
        tabIndex={-1}
        accept={ACCEPT}
        data-testid="quote-file-input"
        onChange={(event) => {
          const picked = event.currentTarget.files?.[0];
          event.currentTarget.value = '';
          const origin = props.composerRef.current;
          if (
            !file &&
            picked &&
            event.currentTarget.isConnected &&
            origin?.isConnected &&
            !origin.closest(INACTIVE)
          ) {
            setFile(picked);
          }
        }}
      />
      {file && <QuoteFileDialog {...props} file={file} close={() => setFile(undefined)} />}
    </>
  );
}

function QuoteFileDialog({
  file,
  close,
  composerRef,
  triggerRef,
  sessionId,
  scope,
}: Omit<Props, 'inputRef'> & { file: File; close: () => void }) {
  const preview = usePreview(file);
  const [origin] = useState(() => composerRef.current);
  // The portal lives under document.body even when its tab is hidden.
  useEffect(() => {
    if (!origin) return;
    const observer = new MutationObserver(() => {
      if (origin.closest(INACTIVE)) close();
    });
    for (let node: HTMLElement | null = origin; node; node = node.parentElement) {
      observer.observe(node, { attributeFilter: ['hidden', 'inert', 'data-active-group'] });
    }
    return () => observer.disconnect();
  }, [origin, close]);
  const [raw, setRaw] = useState(false);
  const rows = preview && 'text' in preview ? preview.rows : undefined;
  const region = useRef<HTMLDivElement>(null);
  const attached = useRef(false);
  const source: QuoteSource = {
    sessionId: sessionId ?? '',
    scope,
    title: sanitizeArtifactTitle(file.name, 'Local file'),
  };
  const ready = preview && 'text' in preview;
  const sourceKey = !ready ? 'pending' : raw ? 'source' : 'preview';
  const selected = useTextSelection(region, sourceKey, textSelectedInside);
  const selection = ready ? selected : { text: '' };
  const tooLong = typeof selection.text === 'string' && selection.text.length > MAX_QUOTE_CHARS;
  const ask = (chosen: SelectionSnapshot) => {
    // The dialog is portalled. Route through the original composer element
    // so the chat group and inactive-pane checks still apply.
    if (!ready || !origin?.isConnected || origin !== composerRef.current || attached.current)
      return;
    if (attachSelectedText(source, chosen, origin)) {
      attached.current = true;
      close();
    }
  };

  return (
    <ModalShell
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
      title="Quote from a file"
      subtitle="The file stays on this device. Only the selected text and file label are included when you send your message."
      size="xl"
      scrollBody
      onOpenAutoFocus={(event) => {
        if (region.current) {
          event.preventDefault();
          region.current.focus();
        }
      }}
      onCloseAutoFocus={(event) => {
        event.preventDefault();
        const target = attached.current ? origin : triggerRef.current;
        if (composerRef.current === origin && target?.isConnected && !target.closest(INACTIVE)) {
          target.focus();
        }
      }}
      footer={
        <>
          <Button type="button" variant="secondary" onClick={close}>
            Cancel
          </Button>
          <Button
            type="button"
            disabled={tooLong || !hasSelectedText(selection.text)}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => ask(selection)}
          >
            Ask about it
          </Button>
        </>
      }
    >
      <div className="br-quote-file__header">
        <bdi>{source.title}</bdi>
        {rows && (
          <Button type="button" size="sm" variant="secondary" onClick={() => setRaw(!raw)}>
            {raw ? 'Show table' : 'Show original text'}
          </Button>
        )}
      </div>
      {rows && !raw && rows.length - 1 > MAX_ROWS && (
        <p className="text-secondary text-text-muted">
          Showing the first {MAX_ROWS} of {rows.length - 1} rows. Choose Show original text to see
          all rows.
        </p>
      )}
      <QuotedTextSelection
        source={source}
        sourceKey={sourceKey}
        selection={selection}
        readOnly={!ready}
        onAsk={ask}
      >
        <div
          ref={region}
          role="region"
          aria-label="Local file contents"
          tabIndex={0}
          className="br-quote-file__contents"
          data-testid={ready ? 'quote-file-preview' : undefined}
          onKeyDown={(event) => {
            if (
              (event.ctrlKey || event.metaKey) &&
              event.key.toLowerCase() === 'a' &&
              preview &&
              'text' in preview
            ) {
              event.preventDefault();
              const root = event.currentTarget;
              root.ownerDocument.getSelection()?.selectAllChildren(root);
            }
          }}
        >
          {!preview ? (
            <p role="status">Reading file…</p>
          ) : 'error' in preview ? (
            <p role="alert">{preview.error}</p>
          ) : rows && !raw ? (
            <DelimitedTable rows={rows} maxRows={MAX_ROWS} quotedColumn="number" />
          ) : (
            <pre>{preview.text}</pre>
          )}
        </div>
      </QuotedTextSelection>
      {ready && (
        <p className="br-quote-file__hint text-secondary text-text-muted" role="status">
          {tooLong
            ? `Select at most ${MAX_QUOTE_CHARS.toLocaleString()} characters.`
            : 'Select the passage you want to ask about.'}
        </p>
      )}
    </ModalShell>
  );
}
