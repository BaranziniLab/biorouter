import { useEffect, useRef, useState } from 'react';
import { MainAppearanceThemeProvider } from '../../contexts/ThemeContext';
import { shortcutSystem } from '../../shortcuts/platform';
import { clipboardKeyText } from '../../shortcuts/systemKeys';
import { PageHeader } from '../Layout/PageHeader';
import { ReadableContent } from '../Layout/ReadableContent';
import { Button } from '../ui/button';
import { Note } from '../ui/note';
import { Textarea } from '../ui/textarea';
import { DICTATION_ACTIONS, dictationMessage } from './copy';

/**
 * The Dictate to clipboard review card. Its window shows main's appearance (DD-99): the family
 * and the mode the person chose in a chat window, followed live while the card is open, even
 * when no chat window exists and this window's session holds no theme of its own.
 */
export default function DictationReviewCard() {
  return (
    <MainAppearanceThemeProvider>
      <ReviewCard />
    </MainAppearanceThemeProvider>
  );
}

function ReviewCard() {
  const [text, setText] = useState('');
  const [message, setMessage] = useState('');
  const [confirmPrivate, setConfirmPrivate] = useState(false);
  const [retry, setRetry] = useState(false);
  // Copy reads the clipboard back in main (`dictation:anywhere:review-copy`), as the first copy
  // did; a copy the clipboard did not keep says so here rather than looking done.
  const [copyFailed, setCopyFailed] = useState(false);
  const lastRevision = useRef(-1);
  const [displayedRevision, setDisplayedRevision] = useState(-1);
  const expiresAt = useRef<number | null>(null);
  const expiryTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => {
    let mounted = true;
    const receive = (next: {
      text?: string;
      message?: string;
      confirmPrivate?: boolean;
      retry?: boolean;
      expiresAt: number | null;
      revision: number;
    }) => {
      if (!mounted || next.revision < lastRevision.current) return;
      const changed = next.revision !== lastRevision.current;
      lastRevision.current = next.revision;
      expiresAt.current = next.expiresAt;
      setDisplayedRevision(next.revision);
      if (expiryTimer.current) clearTimeout(expiryTimer.current);
      const live = next.expiresAt !== null && Date.now() < next.expiresAt;
      setText(live ? (next.text ?? '') : '');
      setMessage(next.message ?? '');
      setConfirmPrivate(next.confirmPrivate === true);
      setRetry(next.retry === true);
      if (changed) setCopyFailed(false);
      if (live && next.text) {
        const revision = next.revision;
        expiryTimer.current = setTimeout(
          () => {
            if (lastRevision.current === revision) setText('');
            expiryTimer.current = null;
          },
          Math.max(0, next.expiresAt! - Date.now())
        );
      }
    };
    const remove = window.electron.onDictationAnywhereReview?.(receive);
    void window.electron.dictationAnywhereReviewGet?.().then((next) => {
      if (next) receive(next);
    });
    return () => {
      mounted = false;
      lastRevision.current = -1;
      expiresAt.current = null;
      remove?.();
      if (expiryTimer.current) clearTimeout(expiryTimer.current);
    };
  }, []);
  const copy = async () => {
    const revision = displayedRevision;
    const live = () =>
      revision === lastRevision.current &&
      expiresAt.current !== null &&
      Date.now() < expiresAt.current;
    if (!live()) return;
    setCopyFailed(false);
    let copied = false;
    try {
      copied = (await window.electron.dictationAnywhereReviewCopy?.(revision)) === true;
    } catch {
      copied = false;
    }
    if (live()) setCopyFailed(!copied);
  };
  return (
    <main className="min-h-screen bg-background-canvas" aria-label="Dictation review">
      <PageHeader title="Dictation" />
      <ReadableContent size="chat" className="space-y-4 px-4 py-4">
        {message && (
          <Note tone="neutral" role="status">
            {message}
          </Note>
        )}
        {retry && (
          <div className="flex flex-wrap gap-2">
            <Button
              type="button"
              variant="default"
              onClick={() => void window.electron.dictationAnywhereReviewRetry?.()}
            >
              {DICTATION_ACTIONS.retry}
            </Button>
          </div>
        )}
        {confirmPrivate && (
          <div className="flex flex-wrap gap-2">
            <Button
              type="button"
              variant="secondary"
              onClick={() => void window.electron.dictationAnywherePrivateChoice?.(true)}
            >
              Include
            </Button>
            <Button
              type="button"
              variant="default"
              onClick={() => void window.electron.dictationAnywherePrivateChoice?.(false)}
            >
              Public terms only
            </Button>
          </div>
        )}
        {text && (
          <div className="space-y-4">
            <Note tone="info">{dictationMessage('MSG-CLIPBOARD-EXPLAIN')}</Note>
            <Textarea aria-label="Dictated text" readOnly value={text} />
            <Button
              type="button"
              variant={confirmPrivate ? 'secondary' : 'default'}
              onClick={() => void copy()}
            >
              Copy
            </Button>
            {copyFailed && (
              <Note tone="neutral" role="status">
                {dictationMessage('MSG-CLIPBOARD-COPY-FAILED', {
                  key: clipboardKeyText('C', shortcutSystem()),
                })}
              </Note>
            )}
          </div>
        )}
      </ReadableContent>
    </main>
  );
}
