// Health of a node for the sidebar dot, from its session with this service and its links in the
// overview's topology:
//   online   (green)  connected, and every link is connected
//   degraded (yellow) connected, but some link is not (e.g. a base station cannot reach a server).
//                     Links from nodes that are themselves offline are not held against the server.
//   down     (red)    not connected to this service at the moment
//   unknown  (grey)   never connected to this service
const LINK_STATES = {
  disconnected: 'disconnected',
  suspended: 'suspended',
  protocol_mismatch: 'protocol version mismatch',
  never: 'never connected',
  unknown: 'not reported',
};

function linkProblem(link) {
  if (link.state === 'connected') return link.stale ? 'reported by an offline node' : null;
  return LINK_STATES[link.state] ?? link.state;
}

// -> { dot: 'online' | 'degraded' | 'down' | 'unknown', problems: [text] }
export function nodeHealth(overview, node) {
  if (node.status?.state !== 'online') {
    const never = node.status?.state !== 'stale' && !node.last_seen_ms;
    return { dot: never ? 'unknown' : 'down', problems: [] };
  }
  const problems = [];
  if (node.status.phase !== 'live') problems.push(`session ${node.status.phase}`);

  const id = `node:${node.key}`;
  const retired = new Set(overview.nodes.filter((n) => n.origin === 'retired').map((n) => `node:${n.key}`));
  const offline = new Set(overview.nodes.filter((n) => n.status?.state !== 'online').map((n) => `node:${n.key}`));
  for (const link of overview.topology.links) {
    if (link.kind === 'control' || (link.from !== id && link.to !== id)) continue;
    if (retired.has(link.from) || retired.has(link.to)) continue;
    // A server is not unhealthy because a client of it is down; that client has its own dot.
    if (link.to === id && offline.has(link.from)) continue;
    const problem = linkProblem(link);
    if (problem) problems.push(`${link.detail}: ${problem}`);
  }
  return { dot: problems.length ? 'degraded' : 'online', problems };
}
