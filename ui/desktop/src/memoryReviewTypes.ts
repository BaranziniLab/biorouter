export type MemoryReviewAction = 'approve' | 'dismiss' | 'revoke';
export type MemoryReviewScope = 'project' | 'user';

export interface MemoryReviewDraft {
  id: string;
  sourceId?: string;
  fact?: string;
  scope: MemoryReviewScope;
  projectDirectory?: string;
  classification?: string;
  institution?: string;
  state: 'pending' | 'accepted';
  destination: string;
}

export interface MemoryReviewPage {
  drafts: MemoryReviewDraft[];
  nextCursor?: string;
}
