import { useEffect, useState } from 'react';
import type { HistoryLine } from '../../api';
import { ModalShell } from '../ModalShell';
import { Button } from '../ui/button';
import { Note } from '../ui/note';
import { SKILL_UPDATES_COPY } from './copy';
import { historyLineText, readSkillUpdateHistory } from './skillUpdates';

/**
 * Update history, newest first: every change the update engine made or held, one line each,
 * from `<state>/skill-updates/updates.jsonl` (`GET /skills/updates/history`). A person whose
 * analysis changed between two runs can see when a skill changed, from what, and why.
 */
export default function SkillUpdateHistoryDialog({ onClose }: { onClose: () => void }) {
  const [lines, setLines] = useState<HistoryLine[] | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let live = true;
    readSkillUpdateHistory()
      .then((history) => live && setLines(history))
      .catch(() => live && setFailed(true));
    return () => {
      live = false;
    };
  }, []);
  return (
    <ModalShell
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      size="lg"
      title={SKILL_UPDATES_COPY.historyTitle}
      scrollBody
      footer={
        <Button variant="secondary" onClick={onClose}>
          {SKILL_UPDATES_COPY.historyClose}
        </Button>
      }
    >
      {failed && (
        <Note tone="danger" role="alert">
          {SKILL_UPDATES_COPY.historyFailed}
        </Note>
      )}
      {lines && lines.length === 0 && (
        <p className="text-supporting text-text-muted">{SKILL_UPDATES_COPY.historyEmpty}</p>
      )}
      {lines && lines.length > 0 && (
        <ul className="flex flex-col gap-2" data-testid="skill-update-history">
          {lines.map((line, index) => (
            <li key={`${line.time}-${line.skill}-${index}`} className="min-w-0 text-supporting">
              <span className="text-text-default">{line.skill}</span>
              <span className="text-text-muted"> · {historyLineText(line)}</span>
              {line.reason && <span className="block text-text-muted">{line.reason}</span>}
            </li>
          ))}
        </ul>
      )}
    </ModalShell>
  );
}
