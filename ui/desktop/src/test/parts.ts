/**
 * One part of a long list of cases that several test files share, from 1: every `parts`-th case.
 * Neighbors go to different parts, so put cases that cost about the same next to each other.
 */
export const partOf = <T>(cases: readonly T[], part: number, parts: number) =>
  cases.filter((_, i) => i % parts === part - 1);
