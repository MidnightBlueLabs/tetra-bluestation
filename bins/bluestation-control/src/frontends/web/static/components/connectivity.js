// Connectivity panel: the endpoints the node connects to, and the peers connected to its own
// servers, from `detail.connectivity`. Shared by every node view.
import { h } from './dom.js';
import { ago } from './format.js';
import { panel } from './freshness.js';
import { table } from './table.js';

const NO_DATA = { freshness: 'unknown', as_of_ms: null, data: { outbound: [], inbound: [] } };
const STATE_DOTS = { Connected: 'online', Disconnected: 'stale', Suspended: 'stale', ProtocolMismatch: 'down' };
const STATE_LABELS = { ProtocolMismatch: 'protocol version mismatch' };

export function connectivityPanel(detail) {
  const connectivity = detail.connectivity ?? NO_DATA;
  const { outbound, inbound } = connectivity.data;
  const content = [
    table([
      {
        title: 'Connects to',
        value: (e) => h('span', {}, `${e.kind} `, h('span', { class: 'mono' }, `${e.tls ? 'wss' : 'ws'}://${e.address}`), e.is_requester ? h('span', { class: 'note' }, ' (this service)') : null),
      },
      { title: 'State', value: (e) => h('span', { class: 'status', dataset: { status: STATE_DOTS[e.state] ?? 'unknown' } }, STATE_LABELS[e.state] ?? e.state.toLowerCase()) },
      { title: 'Login', value: (e) => (e.username ? h('span', { class: 'mono' }, e.username) : '–') },
      { title: 'Used for', value: (e) => (e.usage.length ? e.usage.join(', ') : '–') },
      { title: 'Since', value: (e) => ago(e.since_unix_ms) },
    ], outbound, 'Connects to no remote endpoints.'),
  ];
  if (inbound.length > 0) {
    content.push(
      h('h3', { class: 'subhead' }, `Connected to this node (${inbound.length})`),
      table([
        { title: 'Kind', value: (s) => s.kind },
        { title: 'Login', value: (s) => (s.username ? h('span', { class: 'mono' }, s.username) : 'unauthenticated') },
        { title: 'From', value: (s) => h('span', { class: 'mono' }, s.peer) },
        { title: 'Since', value: (s) => ago(s.since_unix_ms) },
      ], inbound),
    );
  }
  return panel('Connectivity', connectivity, ...content);
}
