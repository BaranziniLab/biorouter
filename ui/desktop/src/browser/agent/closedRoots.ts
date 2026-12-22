/**
 * The form fields inside closed shadow roots (BB-13). Script cannot look into one, not even from
 * Biorouter's isolated world, so the whole-document scan misses them; `DOM.getDocument` with
 * `pierce` does not. Pure, so the Vitest suite feeds it recorded trees.
 */

export type PiercedNode = {
  backendNodeId: number;
  nodeType: number;
  nodeName: string;
  localName?: string;
  attributes?: string[];
  children?: PiercedNode[];
  shadowRoots?: PiercedNode[];
  contentDocument?: PiercedNode;
  frameId?: string;
  shadowRootType?: string;
};

export type ClosedField = {
  backendNodeId: number;
  /** The same-process frame it is in; null for the document the tree starts at. */
  frameId: string | null;
};

const FIELD_TAGS: ReadonlySet<string> = new Set(['input', 'textarea', 'select']);
const FIELD_ROLES: ReadonlySet<string> = new Set(['textbox', 'searchbox', 'spinbutton']);

/** A control, an editable box, or an element that says what is typed in it. */
function isField(node: PiercedNode): boolean {
  if (FIELD_TAGS.has((node.localName ?? node.nodeName).toLowerCase())) return true;
  const list = node.attributes ?? [];
  for (let i = 0; i + 1 < list.length; i += 2) {
    if (list[i] === 'contenteditable' || list[i] === 'autocomplete') return true;
    if (list[i] === 'role' && FIELD_ROLES.has(list[i + 1])) return true;
  }
  return false;
}

export function fieldsInClosedRoots(root: PiercedNode): ClosedField[] {
  const out: ClosedField[] = [];
  const stack: Array<{ node: PiercedNode; closed: boolean; frameId: string | null }> = [
    { node: root, closed: false, frameId: null },
  ];
  while (stack.length > 0) {
    const { node, closed, frameId } = stack.pop()!;
    if (closed && isField(node)) out.push({ backendNodeId: node.backendNodeId, frameId });
    for (const child of node.children ?? []) stack.push({ node: child, closed, frameId });
    for (const shadow of node.shadowRoots ?? []) {
      // The browser's own parts of an input: never a page's field.
      if (shadow.shadowRootType === 'user-agent') continue;
      stack.push({ node: shadow, closed: closed || shadow.shadowRootType === 'closed', frameId });
    }
    if (node.contentDocument)
      stack.push({ node: node.contentDocument, closed: false, frameId: node.frameId ?? frameId });
  }
  return out;
}
