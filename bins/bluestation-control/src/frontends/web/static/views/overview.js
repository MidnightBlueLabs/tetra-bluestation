// `#/`: key figures, the whole network as a graph, and a table of every node.
import { h, placeholder } from '../components/dom.js';
import { ago, duration, liveMsCount, nodeTypeName, status } from '../components/format.js';
import { card, count } from '../components/freshness.js';
import { isDragging, legend, networkGraph, resetLayout } from '../components/graph.js';
import { table } from '../components/table.js';
import { nodeHref } from '../router.js';
import { store } from '../store.js';
import { GROUPS } from './registry.js';

// Re-render the node table this often, so "last seen" stays current.
const TICK_MS = 10000;

function kpi(label, value, note, tone) {
  return h('div', { class: 'kpi', dataset: tone ? { tone } : {} },
    h('div', { class: 'kpi-label' }, label),
    h('div', { class: 'kpi-value' }, value),
    note ? h('div', { class: 'kpi-note' }, note) : null);
}

function storeHealth(health) {
  if (health?.last_error) return { value: 'Error', note: health.last_error, tone: 'error' };
  if (health?.dropped_total > 0) return { value: 'Degraded', note: `${health.dropped_total} writes dropped`, tone: 'warn' };
  return { value: 'OK', note: health?.queued ? `${health.queued} writes queued` : 'All history written' };
}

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
    ['Nodes online', [String(online), h('small', {}, `/ ${nodes.length}`)],
      never ? `${never} never connected` : online === nodes.length ? 'All declared nodes' : `${nodes.length - online} offline`,
      online < nodes.length && nodes.length - online - never > 0 ? 'warn' : null],
    ['Registered MSes', String(mses), `on ${stations.length} live base ${stations.length === 1 ? 'station' : 'stations'}`],
    ['Network links up', [String(up), h('small', {}, `/ ${links.length}`)], 'Brew and Netcom', up < links.length ? 'warn' : null],
    ['External endpoints', String(external), 'Not declared nodes'],
    ['History store', db.value, db.note, db.tone],
  ];
}

function lastContact(n) {
  if (n.status.state === 'online') return n.connected_ms ? `connected for ${duration(Date.now() - n.connected_ms)}` : 'connected';
  return n.last_seen_ms ? `seen ${ago(n.last_seen_ms)}` : 'never';
}

function nodesTable(overview) {
  const order = new Map(GROUPS.map((g, i) => [g.type, i]));
  const rank = (n) => order.get(n.node_type) ?? GROUPS.length;
  const rows = [...overview.nodes].sort((a, b) => rank(a) - rank(b) || a.label.localeCompare(b.label));
  return table([
    {
      title: 'Node',
      value: (n) => h('a', { href: nodeHref(n.key), class: 'status', dataset: { status: status(n.status).dot } }, n.label),
    },
    { title: 'Key', value: (n) => n.key, className: 'mono' },
    { title: 'Type', value: (n) => nodeTypeName(n.node_type) },
    {
      title: 'Status',
      value: (n) => {
        const st = status(n.status);
        return h('span', { class: 'status pill', dataset: { status: st.dot } }, n.origin === 'retired' ? `${st.text}, retired` : st.text);
      },
    },
    { title: 'Version', value: (n) => n.version ?? '–', className: 'mono' },
    { title: 'MSes', value: (n) => (n.node_type === 'BaseStation' ? String(liveMsCount(n) ?? '–') : ''), className: 'num' },
    { title: 'Last contact', value: lastContact },
  ], rows, 'No nodes declared.');
}

export function render(container) {
  const reset = h('button', { type: 'button', class: 'button', title: 'Forget dragged positions and lay out again' }, 'Reset layout');
  const subtitle = h('p', { class: 'page-subtitle' }, 'Every node, this control service, and the links between them.');
  const kpis = h('div', { class: 'kpis' });
  const graphBody = h('div', {});
  const nodesBody = h('div', {});
  const nodesTitle = h('span', {}, 'Nodes');
  container.append(
    h('div', { class: 'page-head' }, h('div', {}, h('h1', {}, 'Network overview'), subtitle), reset),
    kpis,
    card('Topology', { hint: 'Click a node to open it; drag to rearrange.', className: 'graph-panel', footer: legend() }, graphBody),
    card(nodesTitle, {}, nodesBody),
  );

  let shownGraph = null;
  let shownFigures = null;
  let shownNodes = null;
  let pending = false;
  const drawGraph = (overview, force) => {
    // Only what the graph shows; the store health in the overview changes all the time.
    const current = JSON.stringify([overview.nodes, overview.topology]);
    if (!force && current === shownGraph) return;
    if (isDragging()) {
      pending = true;
      return;
    }
    shownGraph = current;
    pending = false;
    graphBody.replaceChildren(networkGraph(overview, {
      onOpen: (key) => {
        window.location.hash = nodeHref(key);
      },
      onLayoutChange: () => {
        if (pending) draw(true);
      },
    }));
  };
  const drawFigures = (overview) => {
    const current = JSON.stringify([overview.nodes, overview.topology, overview.store]);
    if (current === shownFigures) return;
    shownFigures = current;
    kpis.replaceChildren(...figures(overview).map(([label, value, note, tone]) => kpi(label, value, note, tone)));
  };
  const drawNodes = (overview, force) => {
    const current = JSON.stringify(overview.nodes);
    if (!force && current === shownNodes) return;
    shownNodes = current;
    nodesTitle.replaceChildren('Nodes', count(overview.nodes.length));
    nodesBody.replaceChildren(nodesTable(overview));
  };
  function draw(force = false) {
    const overview = store.get().overview;
    if (!overview) {
      graphBody.replaceChildren(placeholder('Loading…'));
      return;
    }
    drawFigures(overview);
    drawGraph(overview, force);
    drawNodes(overview, force);
  }
  reset.addEventListener('click', () => {
    resetLayout();
    draw(true);
  });
  const unsubscribe = store.subscribe(() => draw());
  const tick = setInterval(() => {
    const overview = store.get().overview;
    if (overview && !window.getSelection()?.toString()) drawNodes(overview, true);
  }, TICK_MS);
  draw();
  return () => {
    clearInterval(tick);
    unsubscribe();
  };
}
