import { useEffect, useState } from 'react';
import {
  AUTO_COMPACT_DEFAULT_THRESHOLD,
  AUTO_COMPACT_THRESHOLD_KEY,
} from '../../../utils/autoCompactTrigger';
import { useConfig } from '../../ConfigContext';
import { Input } from '../../ui/input';
import { SettingRow } from '../../ui/setting-row';

function percent(value: unknown): string {
  const threshold = typeof value === 'number' ? value : AUTO_COMPACT_DEFAULT_THRESHOLD;
  return String(threshold > 0 && threshold < 1 ? Number((threshold * 100).toFixed(6)) : 0);
}

export function AutoCompactionRow() {
  const { read, upsert } = useConfig();
  const [saved, setSaved] = useState(percent(AUTO_COMPACT_DEFAULT_THRESHOLD));
  const [value, setValue] = useState(saved);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string>();

  useEffect(() => {
    let active = true;
    void read(AUTO_COMPACT_THRESHOLD_KEY, false)
      .then((threshold) => {
        if (!active) return;
        const current = percent(threshold);
        setSaved(current);
        setValue(current);
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, [read]);

  const save = async () => {
    if (value === saved || saving) return;
    const threshold = Number(value);
    if (value.trim() === '' || !Number.isFinite(threshold) || threshold < 0 || threshold >= 100) {
      setError('Enter a percentage from 0 up to, but below, 100.');
      return;
    }
    setSaving(true);
    setError(undefined);
    try {
      await upsert(AUTO_COMPACT_THRESHOLD_KEY, threshold / 100, false);
      const current = percent(threshold / 100);
      setSaved(current);
      setValue(current);
    } catch {
      setError('Could not save the default.');
    } finally {
      setSaving(false);
    }
  };

  return (
    <SettingRow
      data-setting-id="contexts.auto_compaction"
      label="Default auto-compaction (%)"
      help="Chats inherit this percentage of the model’s context window unless they set their own. Set it to 0 to turn automatic compaction off by default."
      status={error}
    >
      <Input
        type="number"
        min={0}
        max={99.999999}
        step="any"
        className="w-24"
        value={value}
        disabled={saving}
        onChange={(event) => {
          setError(undefined);
          setValue(event.target.value);
        }}
        onBlur={() => void save()}
        onKeyDown={(event) => {
          if (event.key === 'Enter') event.currentTarget.blur();
        }}
      />
    </SettingRow>
  );
}
