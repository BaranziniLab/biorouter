import { useEffect, useId, useRef, useState } from 'react';
import { Button } from '../components/ui/button';
import { Textarea } from '../components/ui/textarea';
import { literal } from './composerDraft';
import type { Delivery, Prompt, RendererAction } from './protocol';

export interface Question {
  event: RendererAction;
  text: string;
}

interface QuestionProps {
  question: Question;
  onPrompt: Prompt;
  close: () => void;
}

export function InlineQuestion({ question, onPrompt, close }: QuestionProps) {
  const [value, setValue] = useState(question.text);
  const [failed, setFailed] = useState(false);
  const field = useRef<HTMLTextAreaElement>(null);
  const busy = useRef(false);
  const id = useId();
  const text = value.trim();
  const tooLong = new TextEncoder().encode(text).length > 8192;
  const reserved = text !== literal(text);
  const disabled = !text || tooLong || reserved;
  useEffect(() => {
    const input = field.current;
    if (!input) return;
    input.focus();
    const start = question.text.indexOf('?');
    if (start >= 0) input.setSelectionRange(question.text.lastIndexOf('\n', start) + 1, start + 1);
  }, [question]);

  function deliver(mode: Delivery) {
    if (busy.current || disabled) return;
    busy.current = true;
    try {
      if (onPrompt(text, question.event, mode) !== false) {
        close();
        return;
      }
    } catch {
      // The handoff failed. Keep the unsent question here for recovery.
    }
    busy.current = false;
    setFailed(true);
  }

  return (
    <div
      className="br-a2ui-question"
      data-a2ui-editor=""
      onKeyDown={(event) => {
        if (event.key === 'Escape' && !event.nativeEvent.isComposing) {
          event.preventDefault();
          close();
        }
        event.stopPropagation();
      }}
    >
      <label htmlFor={id}>Ask about it</label>
      <Textarea
        ref={field}
        id={id}
        rows={Math.min(8, value.split('\n').length + 1)}
        value={value}
        onChange={(event) => {
          setValue(event.target.value);
          setFailed(false);
        }}
        autoComplete="off"
        aria-describedby={id + '-help'}
        aria-invalid={tooLong || reserved || failed}
      />
      <p className="br-a2ui-guide" id={id + '-help'} role="status">
        {failed
          ? 'Your question is still here. Check this chat and try again.'
          : tooLong
            ? 'Shorten the question or select less data.'
            : reserved
              ? 'Use plain text without commands or control markers.'
              : 'Review the text above. This chat will queue your question if a reply is in progress.'}
      </p>
      <div>
        <Button type="button" size="sm" variant="ghost" onClick={close}>
          Cancel
        </Button>
        <Button
          type="button"
          size="sm"
          variant="secondary"
          disabled={disabled}
          onClick={() => deliver('draft')}
        >
          Add to draft
        </Button>
        <Button type="button" size="sm" disabled={disabled} onClick={() => deliver('submit')}>
          Send
        </Button>
      </div>
    </div>
  );
}
