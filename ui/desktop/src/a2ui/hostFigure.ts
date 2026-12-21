import type { Content, EmbeddedResource } from '../api';
import type { HtmlArtifact } from '../components/artifacts/artifactTypes';
import {
  artifactSourceFromResource,
  artifactSourceFromResourceLink,
} from '../components/artifacts/artifactUtils';
import { CATALOG_ID, type Surface } from './protocol';

/**
 * The surface around a page that came without one: a figure from code execution, a page another
 * extension made, a figure of an old chat. It is built here, in code, and never read from content,
 * so an answer cannot claim a page by naming it.
 */
export function hostFigureSurface({
  key,
  title,
  caption,
}: {
  key: string;
  title: string;
  caption?: string;
}): Surface {
  return {
    surfaceId: key,
    catalogId: CATALOG_ID,
    components: new Map([
      [
        'root',
        {
          id: 'root',
          component: 'Figure',
          kind: 'custom',
          title,
          summary: title, // the catalog asks for one, and the title is all that is known
          ...(caption ? { caption } : {}),
        },
      ],
    ]),
    dataModel: {},
  };
}

const FIGURE_TOOLS = /^(?:a2ui|autovisualiser|autovisualizer)__render_(?:figure|dashboard)$/;
const CODE_EXECUTION = 'code_execution__execute_code';
const FIGURE_ID = /^[a-z0-9][a-z0-9-]{0,39}$/;
const APP_URI = /^ui:\/\/agent[-_]drafter\//i;

function record(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

/** A report is a page of figures. It is read in the side panel and cut short in the answer. */
export const isReport = ({ sourceUri, figure }: HtmlArtifact) =>
  /^ui:\/\/dashboard\//i.test(sourceUri ?? '') || figure === 'dashboard' || figure === 'report';

/** Whether the page was made by Biorouter itself, so it needs no line saying where it is from. */
export const isOwnFigure = (tool: string) => FIGURE_TOOLS.test(tool) || tool === CODE_EXECUTION;

/**
 * The pages of one tool result that are drawn in the answer, by the resource each came in, with
 * the key the chat's artifact index gives it (`artifactIndex.ts`): the side panel's tab and the
 * version a figure is are found by that key. An application keeps its card.
 */
export function inlinePages(
  tool: string,
  callId: string,
  contents: readonly Content[]
): Map<Content, HtmlArtifact> {
  const takesIds = isOwnFigure(tool);
  const found = new Map<Content, HtmlArtifact>();
  let nth = 0;
  for (const content of contents) {
    const value = record(content);
    const embedded = record(value?.resource);
    const source = embedded
      ? artifactSourceFromResource({ ...(content as EmbeddedResource), type: 'resource' })
      : typeof value?.uri === 'string'
        ? artifactSourceFromResourceLink(
            content as Parameters<typeof artifactSourceFromResourceLink>[0]
          )
        : null;
    if (!source) continue;
    nth += 1;
    if (source.kind !== 'html' || APP_URI.test(source.sourceUri ?? '')) continue;
    const meta = record(record(embedded?._meta)?.['biorouter/artifact']);
    const text = (name: string, limit: number) => {
      const said = meta?.[name];
      return typeof said === 'string' && said.trim() ? said.trim().slice(0, limit) : undefined;
    };
    const id =
      takesIds && typeof meta?.id === 'string' && FIGURE_ID.test(meta.id) ? meta.id : undefined;
    const kind = text('kind', 40);
    const title = text('title', 160);
    const renderedTitle =
      id &&
      kind === 'vega-lite' &&
      source.sourceUri === `ui://vega-lite/${id}` &&
      (tool === CODE_EXECUTION || tool.endsWith('__render_figure'))
        ? meta?.renderedTitle
        : undefined;
    found.set(content, {
      ...source,
      key: id ? `fig:${id}` : `call:${callId}${nth > 1 ? `:${nth}` : ''}`,
      title: title ?? source.title,
      titleKnown: title !== undefined,
      callId,
      ...(id ? { id } : {}),
      ...(kind ? { figure: kind } : {}),
      ...(typeof renderedTitle === 'string' && renderedTitle ? { renderedTitle } : {}),
    });
  }
  return found;
}
