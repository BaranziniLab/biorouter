const LABEL = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;
const PATH_SEGMENT = /^[A-Za-z0-9._~-]+$/;
const TOOL_NAME = /^[A-Za-z0-9_-]+$/;
const SHA256 = /^[0-9a-f]{64}$/;
const RISKS = new Set(['low', 'medium', 'high']);

const isRecord = (value) => value !== null && typeof value === 'object' && !Array.isArray(value);

function bareHost(host) {
  if (typeof host !== 'string' || host.length > 253) return false;
  const labels = host.split('.');
  return labels.length > 1 && labels.every((label) => LABEL.test(label)) && /^[a-z]/.test(labels.at(-1));
}

function absolutePath(path) {
  return typeof path === 'string' && path.startsWith('/') &&
    (path === '/' || path.slice(1).split('/').every((segment) =>
      PATH_SEGMENT.test(segment) && segment !== '.' && segment !== '..'));
}

function unknownFields(record, fields, parent, report) {
  for (const key of Object.keys(record)) {
    if (!fields.includes(key)) report(parent ? `${parent}.${key}` : key, 'is not a recognized field');
  }
}

// The pending dispatch gate is a release requirement. Keep this check out
// of the cross-repository catalog baseline, which can accept legacy findings.
export function checkRemoteEntry(row, listed, report) {
  if (!Object.hasOwn(row, 'remote_entry')) return;
  if (row.status === 'active' || listed) {
    report('listing', 'cannot be active or appear in the registry before reviewed remote dispatch is available');
  }

  const entry = row.remote_entry;
  if (!isRecord(entry)) {
    report('remote_entry', 'must be an object');
    return;
  }
  unknownFields(entry, ['host', 'path', 'available_tools'], '', report);
  if (!bareHost(entry.host)) report('host', 'must be a bare lowercase DNS hostname');
  if (!absolutePath(entry.path)) report('path', 'must be an absolute path with canonical segments');

  if (!isRecord(entry.available_tools) || Object.keys(entry.available_tools).length === 0) {
    report('available_tools', 'must be a nonempty object keyed by exact tool names');
    return;
  }
  for (const [name, tool] of Object.entries(entry.available_tools)) {
    const field = `available_tools.${name}`;
    if (!TOOL_NAME.test(name)) report(field, 'must name one exact tool');
    if (!isRecord(tool)) {
      report(field, 'must be an object');
      continue;
    }
    unknownFields(tool, ['description', 'risk', 'schema_sha256'], field, report);
    if (typeof tool.description !== 'string' || tool.description.trim() === '') {
      report(`${field}.description`, 'must have a Biorouter-authored description');
    }
    if (!RISKS.has(tool.risk)) report(`${field}.risk`, 'must be low, medium or high');
    if (typeof tool.schema_sha256 !== 'string' || !SHA256.test(tool.schema_sha256)) {
      report(`${field}.schema_sha256`, 'must be a lowercase SHA-256 digest');
    }
  }
}
