import { pointer, record } from './data';
import { resolveComponent, setModelValue } from './engine';
import type { Component, Surface } from './protocol';
import { bound } from './validate';

/** Whether one place in the data holds the other. */
const overlap = (a: string, b: string) => {
  const [one, two] = [pointer(a), pointer(b)];
  return one.slice(0, two.length).every((key, i) => key === two[i]);
};
const reads = (part: Component, path: string) => bound(part).some((own) => overlap(own, path));

/** The view with one value changed. Only the parts that read it are worked out again. */
export function withValue(
  surface: Surface,
  nodes: Map<string, Component>,
  path: string,
  value: unknown
) {
  const edited = { ...surface, dataModel: setModelValue(surface.dataModel, path, value) };
  const next = new Map(nodes);
  for (const part of surface.components.values())
    if (reads(part, path)) next.set(part.id, resolveComponent(edited, part.id));
  return { edited, nodes: next };
}

/** The path each control writes to, by the control's name. */
export function controlPaths(controls: Component): Map<string, string> {
  const fields = Array.isArray(controls.fields) ? controls.fields.filter(record) : [];
  return new Map(
    fields.flatMap(({ name, value }) =>
      typeof name === 'string' && record(value) && typeof value['@path'] === 'string'
        ? [[name, value['@path']] as const]
        : []
    )
  );
}

/** Whether a part shows something that one of these controls moves. Both are as they were written. */
export function isMovedBy(part: Component, controls: Component): boolean {
  return (
    part.component !== 'Controls' &&
    [...controlPaths(controls).values()].some((path) => reads(part, path))
  );
}

/** The rows of controls that move one part, for a place that shows this part alone. */
export function controlsOf({ components }: Surface, id: string): string[] {
  const part = components.get(id);
  if (!part) return [];
  return [...components.values()]
    .filter((other) => other.component === 'Controls' && isMovedBy(part, other))
    .map((other) => other.id);
}
