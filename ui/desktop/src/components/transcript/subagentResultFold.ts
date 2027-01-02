import type { Message } from '../../api';
import { isSubagentResultMessage, readSubagentResult } from './subagentResult';
import { isBlank } from './transcriptRhythm';

/** A shorter run keeps its own rows. */
const MIN_FOLDED_RESULTS = 3;

/**
 * Fold a run of finished subagents into one row: `folds` lists the places each fold takes in the
 * returned messages.
 *
 * Only a result that reads as finished folds. One that failed, stopped early, asks something or
 * could not be read keeps its own row, and so does one the person `opened` before its run was long
 * enough to fold, so the text they are reading stays where it is. The fold stands at its first
 * result and the rows kept out of it follow, so one failure does not cut a run in two and later
 * results only change the fold's count.
 */
export function foldSubagentResults(
  messages: Message[],
  opened: ReadonlySet<string>
): { messages: Message[]; folds: number[][] } {
  const ordered = [...messages];
  const folds: number[][] = [];
  let run: number[] = [];

  const endRun = () => {
    const finished =
      run.length < MIN_FOLDED_RESULTS
        ? []
        : run.filter(
            (at) =>
              !opened.has(messages[at].id ?? '') &&
              readSubagentResult(messages[at])?.outcome === 'completed'
          );
    if (finished.length >= MIN_FOLDED_RESULTS) {
      const places = run.slice(run.indexOf(finished[0]));
      const kept = places.filter((at) => !finished.includes(at));
      [...finished, ...kept].forEach((from, index) => {
        ordered[places[index]] = messages[from];
      });
      folds.push(places.slice(0, finished.length));
    }
    run = [];
  };

  messages.forEach((message, at) => {
    // What the transcript does not draw (the count written for the model) does not end a run.
    if (!message.metadata.userVisible) return;
    if (isSubagentResultMessage(message)) run.push(at);
    else if (run.length > 0 && !isBlank(message, message.role === 'user')) endRun();
  });
  endRun();
  return folds.length > 0 ? { messages: ordered, folds } : { messages, folds };
}
