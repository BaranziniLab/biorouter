import type { EmbeddedResource, ResourceContents } from '../api';
import { MIME } from './protocol';

const PREFIX = 'ui://biorouter/a2ui/';
const address =
  /^ui:\/\/biorouter\/a2ui\/[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/;
const tool =
  /^(?:a2ui|autovisualiser|autovisualizer)__(present_surface|render_figure|render_dashboard)$/;

// These are the existing local artwork addresses emitted by the figure tools.
const dashboardAddress = /^ui:\/\/dashboard\/[a-z0-9-]{1,60}$/;
const vegaLiteAddress = /^ui:\/\/vega-lite\/(?=[a-z0-9-]{1,40}$)[a-z0-9]+(?:-[a-z0-9]+)*$/;
const figureAddress =
  /^ui:\/\/(?:(?:line|scatter|bar|radar|donut|histogram|bubble|area|gauge|volcano|manhattan|heatmap|sunburst|dendrogram|boxplot|wordcloud|kaplanmeier|forest)\/chart|(?:chord|mermaid|sankey)\/diagram|(?:map|treemap)\/visualization|network\/graph|calendar\/heatmap|choropleth\/map|custom\/view)$/;

// Neither a malformed surface nor an untrusted resource at a reserved address
// may fall through to a generic artifact renderer (including its HTML path).
export function reservedResource(resource: ResourceContents): boolean {
  return (
    (typeof resource.uri === 'string' && resource.uri.startsWith(PREFIX)) ||
    (typeof resource.mimeType === 'string' &&
      resource.mimeType.split(';', 1)[0].trim().toLowerCase() === MIME)
  );
}

/** The built-in tools return one surface and, for a generated figure only,
 * one pre-existing offline HTML artifact. Never interpret model text as such a card. */
export function selectToolSurface(name: string, resources: EmbeddedResource[]) {
  const match = tool.exec(name);
  if (!match) return null;
  const candidates = resources.filter(({ resource }) => reservedResource(resource));
  if (candidates.length !== 1) return null;
  const { resource } = candidates[0];
  if (
    resource.mimeType !== MIME ||
    typeof resource.uri !== 'string' ||
    !address.test(resource.uri) ||
    !('text' in resource) ||
    typeof resource.text !== 'string' ||
    'blob' in resource
  )
    return null;
  const cardAddress = match[1] === 'render_dashboard' ? dashboardAddress : figureAddress;
  const cards =
    match[1] === 'present_surface'
      ? []
      : resources.filter(
          ({ resource: item }) =>
            item.mimeType === 'text/html' &&
            typeof item.uri === 'string' &&
            (cardAddress.test(item.uri) ||
              (match[1] === 'render_figure' && vegaLiteAddress.test(item.uri))) &&
            'blob' in item &&
            typeof item.blob === 'string' &&
            !('text' in item)
        );
  return {
    uri: resource.uri,
    source: resource.text,
    /** A view that shows what was made asks nothing. Only one made to be read may. */
    asks: match[1] === 'present_surface',
    figure: cards.length === 1 ? cards[0] : undefined,
  };
}
