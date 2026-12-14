// Key figures of the whole network, shown in the top bar on every page. Details are in the
// tooltips; a figure that needs attention is tinted through `data-tone` (warn | error).
import { h } from './dom.js';
import { liveMsCount } from './format.js';

function storeHealth(health) {
  if (health?.last_error) return { value: 'Error', note: health.last_error, tone: 'error' };
  if (health?.dropped_total > 0) return { value: 'Degraded', note: `${health.dropped_total} writes dropped`, tone: 'warn' };
  return { value: 'OK', note: health?.queued ? `${health.queued} writes queued` : 'All history written' };
}

// `optional` figures make way for the others on narrow screens, unless they need attention.
function figures(overview) {
  const nodes = overview.nodes.filter((n) => n.origin !== 'retired');
  const online = nodes.filter((n) => n.status.state === 'online').length;
  const never = nodes.filter((n) => n.status.state !== 'online' && n.status.state !== 'stale' && !n.last_seen_ms).length;
  const stations = nodes.filter((n) => liveMsCount(n) !== null);
  const mses = stations.reduce((sum, n) => sum + liveMsCount(n), 0);
  const links = overview.topology.links.filter((l) => l.kind !== 'control');
  const up = links.filter((l) => l.state === 'connected' && !l.stale).length;
  const external = overview.topology.externals.length;
  const db = storeHealth(overview.store);
  return [
    {
      label: 'Nodes', title: 'Nodes online', value: String(online), total: nodes.length,
      note: never ? `${never} never connected` : online === nodes.length ? 'All declared nodes' : `${nodes.length - online} offline`,
      tone: online < nodes.length && nodes.length - online - never > 0 ? 'warn' : null,
    },
    {
      label: 'MSes', title: 'Registered MSes', value: String(mses),
      note: `on ${stations.length} live base ${stations.length === 1 ? 'station' : 'stations'}`,
    },
    {
      label: 'Links', title: 'Network links up', value: String(up), total: links.length,
      note: 'Brew and Netcom', tone: up < links.length ? 'warn' : null,
    },
    { label: 'External', title: 'External endpoints', value: String(external), note: 'Not declared nodes', optional: true },
    { label: 'History', title: 'History store', value: db.value, note: db.note, tone: db.tone, optional: true },
  ];
}

function figure({ label, title, value, total, note, tone, optional }) {
  const shown = total === undefined ? value : `${value} of ${total}`;
  return h('span', {
    class: 'netstat-item',
    dataset: { ...(tone ? { tone } : {}), ...(optional ? { optional: '' } : {}) },
    title: `${title}: ${shown}\n${note}`,
  },
  h('span', { class: 'netstat-label' }, label),
  h('span', { class: 'netstat-value' }, value, total === undefined ? null : h('small', {}, `/${total}`)));
}

// Rebuilding the DOM on every store change would reset an open tooltip, so only on visible changes.
let shown = null;

export function renderNetworkStatus(container, overview) {
  const list = overview ? figures(overview) : [];
  const current = JSON.stringify(list);
  if (current === shown) return;
  shown = current;
  container.hidden = list.length === 0;
  container.replaceChildren(...list.map(figure));
}
