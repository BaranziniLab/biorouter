// The config of CI's vitest shards: vitest.config.ts, dealt out by time. vitest's own `--shard`
// gives each runner the same NUMBER of files, and on 2026-12-21 that was 10 minutes of tests on one
// runner and 20 on another. A local run uses vitest.config.ts itself.
import { statSync } from 'node:fs';
import { relative, sep } from 'node:path';
import { mergeConfig } from 'vitest/config';
import { BaseSequencer, type TestSpecification } from 'vitest/node';
import base from './vitest.config';

/**
 * Seconds one worker takes on a hosted Ubuntu runner, for the files whose size is far from saying
 * it: a few lines there draw hundreds of figures, or a case waits as long as a reader would. Medians
 * of five runs of 2026-12-25, brought to one runner's speed. A number that has aged costs some
 * balance and no coverage.
 */
const SECONDS: [RegExp, number][] = [
  [/^src\/components\/transcriptSelection\.browser\.test\.tsx$/, 140],
  [/^src\/browser\/agent\/driver\.fields\.browser\.test\.ts$/, 120],
  [/^src\/components\/artifacts\/InlineArtifact\.browser\.test\.tsx$/, 120],
  [/^src\/components\/BioRouterSidebar\/sidebarFill\.browser\.test\.tsx$/, 115],
  [/^src\/a2ui\/science\/nativeFigures\.browser\.test\.tsx$/, 115],
  [/^src\/a2ui\/figuresNoLook\d+\.browser\.test\.ts$/, 110],
  [/^src\/components\/settings\/pageHeadroom\.browser\.test\.tsx$/, 105],
  [/^src\/browser\/agent\/protectedField\.browser\.test\.ts$/, 100],
  [/^src\/a2ui\/plotCases\d+\.browser\.test\.ts$/, 100],
  [/^src\/a2ui\/figures\.browser\.test\.ts$/, 75],
  [/^src\/components\/crew\/timeline\/Timeline\.test\.tsx$/, 75],
  [/^src\/components\/ui\/surfaceTriggerHint\.browser\.test\.tsx$/, 65],
  [/^src\/a2ui\/ask\/ask\.browser\.test\.tsx$/, 65],
  [/^src\/a2ui\/figuresFit\d+\.browser\.test\.ts$/, 60],
  [/^src\/a2ui\/answering\.browser\.test\.tsx$/, 50],
  [/^src\/a2ui\/plot\.browser\.test\.ts$/, 30],
];

/** Any other file, a new one included, by its size: about 1 s a KiB in a browser, 1/8 s in jsdom. */
function seconds(path: string, moduleId: string) {
  const known = SECONDS.find(([file]) => file.test(path));
  if (known) return known[1];
  const kib = statSync(moduleId).size / 1024;
  return /\.browser\.(test|spec)\./.test(path) ? Math.max(1, kib) : 2 + kib / 8;
}

class BalancedSequencer extends BaseSequencer {
  /** Longest first, and by name where two are equal, so that every runner sees one order. */
  private ranked(files: TestSpecification[]) {
    const { root } = this.ctx.config;
    return files
      .map((spec) => {
        const path = relative(root, spec.moduleId).split(sep).join('/');
        return { spec, path, cost: seconds(path, spec.moduleId) };
      })
      .sort((a, b) => b.cost - a.cost || (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  }

  /** Each file in turn to the shard with the least so far. */
  override async shard(files: TestSpecification[]) {
    const { count, index } = this.ctx.config.shard!;
    const loads = Array<number>(count).fill(0);
    const selected: TestSpecification[] = [];
    for (const { spec, cost } of this.ranked(files)) {
      const target = loads.indexOf(Math.min(...loads));
      loads[target] += cost;
      if (target === index - 1) selected.push(spec);
    }
    return selected;
  }

  /** The long files start first. vitest starts large files first, and the longest here are tiny. */
  override async sort(files: TestSpecification[]) {
    return this.ranked(files).map(({ spec }) => spec);
  }
}

export default mergeConfig(base, { test: { sequence: { sequencer: BalancedSequencer } } });
