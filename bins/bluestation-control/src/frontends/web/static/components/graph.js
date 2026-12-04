// Network graph: this control service, every node, external endpoints, and the links between
// them, drawn as SVG.
//
// Default layout, in bands: subscriber services in a row at the top, network cores in a row at
// the bottom, nodes of unknown type and external endpoints in a column on the left, this
// control service on the right, and base stations in a grid in the middle. Within each band,
// nodes are ordered to untangle the links: by the average position of their neighbours
// (barycentre ordering), then by swapping nodes of the same band while that reduces the
// number of crossing links. Every node can be dragged; a dragged node stays where it was put
// (until "Reset layout"), and the others keep their default place.

import { h } from './dom.js';

const SVG_NS = 'http://www.w3.org/2000/svg';
const PINNED_KEY = 'bsc.graph.pinned';

// Spacing of the layout, in SVG units.
const COL = 170;
const ROW = 150;
const BAND_GAP = 190;
const SIDE_GAP = 230;
const LEFT_ROW = 95;
const MAX_GRID_COLUMNS = 4;
// Clearance a link keeps from nodes it does not connect.
const CLEARANCE = 10;
const UNTANGLE_MAX_NODES = 80;
const MIN_VIEW = { width: 1100, height: 560 };

const RADIUS = { control: 30, network_core: 24, subscriber_service: 22, base_station: 20, other: 20, external: 15 };
const GLYPH = { control: 'CTL', network_core: 'NC', subscriber_service: 'SS', base_station: 'BS', other: '?', external: '' };
const TYPES = { BaseStation: 'base_station', SubscriberService: 'subscriber_service', NetworkCore: 'network_core' };

// Positions survive re-renders for the lifetime of the page; pins survive reloads.
const positions = new Map();
const pinned = new Map(Object.entries(loadPinned()));

function loadPinned() {
  try {
    return JSON.parse(localStorage.getItem(PINNED_KEY) ?? '{}') ?? {};
  } catch {
    return {};
  }
}

function savePinned(present) {
  for (const id of pinned.keys()) {
    if (!present.has(id)) pinned.delete(id);
  }
  localStorage.setItem(PINNED_KEY, JSON.stringify(Object.fromEntries(pinned)));
}

function svg(tag, attrs = {}, ...children) {
  const el = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v !== null && v !== undefined && v !== false) el.setAttribute(k, String(v));
  }
  for (const child of children.flat()) {
    if (child !== null && child !== undefined) el.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
  return el;
}

// Connection state of a node to this service, for its style.
function nodeState(n) {
  if (n.status?.state === 'online') return 'online';
  if (n.status?.state === 'stale' || n.last_seen_ms) return 'offline';
  return 'never';
}

function msLabel(n) {
  if (n.node_type !== 'BaseStation') return null;
  const count = n.ms_count;
  if (!count || count.freshness === 'unknown') return { text: '? MSes', stale: true };
  const word = count.data === 1 ? 'MS' : 'MSes';
  return { text: `${count.data} ${word}`, stale: count.freshness !== 'live' };
}

// Graph model from the overview: { nodes: [{id, type, ...}], edges: [{from, to, link}] }.
function model(overview) {
  const nodes = [{ id: 'control', type: 'control', label: 'This control service', state: 'online' }];
  for (const n of overview.nodes) {
    nodes.push({
      id: `node:${n.key}`,
      key: n.key,
      type: TYPES[n.node_type] ?? 'other',
      label: n.label,
      state: nodeState(n),
      retired: n.origin === 'retired',
      ms: msLabel(n),
      summary: n,
    });
  }
  for (const e of overview.topology.externals) {
    nodes.push({ id: e.id, type: 'external', label: e.label, state: 'external', role: e.role });
  }
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const edges = overview.topology.links
    .filter((l) => byId.has(l.from) && byId.has(l.to))
    .map((l) => ({ from: l.from, to: l.to, link: l }));
  return { nodes, edges, byId };
}

const BANDS = {
  control: 'right',
  subscriber_service: 'top',
  network_core: 'bottom',
  base_station: 'middle',
  other: 'left',
  external: 'left',
};

function band(node) {
  return BANDS[node.type] ?? 'left';
}

function mean(values) {
  return values.length ? values.reduce((a, b) => a + b, 0) / values.length : null;
}

// Positions of the nodes of each band, in the given order.
function place(order) {
  const pos = new Map();
  const middle = order.middle;
  const rows = Math.max(1, Math.ceil(middle.length / MAX_GRID_COLUMNS));
  const cols = Math.max(1, Math.ceil(middle.length / rows));
  // Column-major, so the order runs from left to right also across several rows. Odd rows are
  // shifted by half a column, so links do not run along a row through other nodes.
  middle.forEach((n, i) => {
    const col = Math.floor(i / rows);
    const row = i % rows;
    const shift = rows > 1 ? ((row % 2) - 0.5) * (COL / 2) : 0;
    pos.set(n.id, { x: (col - (cols - 1) / 2) * COL + shift, y: (row - (rows - 1) / 2) * ROW });
  });
  const halfWidth = ((cols - 1) / 2) * COL;
  const halfHeight = ((rows - 1) / 2) * ROW;
  const row = (nodes, y) => {
    const span = Math.max(cols, nodes.length);
    const step = nodes.length > 1 ? Math.max(COL, ((span - 1) * COL) / (nodes.length - 1)) : 0;
    nodes.forEach((n, i) => pos.set(n.id, { x: (i - (nodes.length - 1) / 2) * step, y }));
  };
  row(order.top, -halfHeight - BAND_GAP);
  row(order.bottom, halfHeight + BAND_GAP);
  order.left.forEach((n, i) => pos.set(n.id, { x: -halfWidth - SIDE_GAP, y: (i - (order.left.length - 1) / 2) * LEFT_ROW }));
  order.right.forEach((n, i) => pos.set(n.id, { x: halfWidth + SIDE_GAP, y: (i - (order.right.length - 1) / 2) * ROW }));
  return pos;
}

// Order every band by the average position of each node's neighbours, a few rounds.
function barycentreOrder(graph) {
  const order = { top: [], middle: [], bottom: [], left: [], right: [] };
  const byLabel = (a, b) => (a.label ?? '').localeCompare(b.label ?? '') || a.id.localeCompare(b.id);
  for (const n of [...graph.nodes].sort(byLabel)) order[band(n)].push(n);

  // Links to this service reach every node, so they say nothing about order.
  const neighbours = new Map(graph.nodes.map((n) => [n.id, []]));
  for (const e of graph.edges.filter((e) => e.link.kind !== 'control')) {
    neighbours.get(e.from).push(e.to);
    neighbours.get(e.to).push(e.from);
  }
  const sortBy = (nodes, pos, axis, ofBands) => {
    const key = new Map(nodes.map((n) => {
      const values = neighbours.get(n.id).filter((id) => ofBands.has(band(graph.byId.get(id)))).map((id) => pos.get(id)[axis]);
      return [n.id, mean(values) ?? pos.get(n.id)[axis]];
    }));
    nodes.sort((a, b) => key.get(a.id) - key.get(b.id));
  };
  const rows = new Set(['top', 'bottom']);
  for (let round = 0; round < 4; round++) {
    sortBy(order.middle, place(order), 'x', rows);
    let pos = place(order);
    sortBy(order.top, pos, 'x', new Set(['middle', 'left']));
    sortBy(order.bottom, pos, 'x', new Set(['middle', 'left']));
    pos = place(order);
    sortBy(order.left, pos, 'y', new Set(['middle', 'top', 'bottom']));
  }
  return order;
}

function crosses(p1, p2, p3, p4) {
  const orient = (a, b, c) => Math.sign((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x));
  return orient(p1, p2, p3) * orient(p1, p2, p4) < 0 && orient(p3, p4, p1) * orient(p3, p4, p2) < 0;
}

function crossings(edges, pos) {
  let count = 0;
  for (let i = 0; i < edges.length; i++) {
    for (let j = i + 1; j < edges.length; j++) {
      const a = edges[i];
      const b = edges[j];
      if (a.from === b.from || a.from === b.to || a.to === b.from || a.to === b.to) continue;
      if (crosses(pos.get(a.from), pos.get(a.to), pos.get(b.from), pos.get(b.to))) count++;
    }
  }
  return count;
}

// Swap the places of two nodes of the same band while that reduces crossings.
function untangle(graph, pos) {
  const movable = graph.nodes.filter((n) => !pinned.has(n.id));
  if (movable.length > UNTANGLE_MAX_NODES) return;
  let best = crossings(graph.edges, pos);
  for (let pass = 0; pass < 4 && best > 0; pass++) {
    let improved = false;
    for (let i = 0; i < movable.length; i++) {
      for (let j = i + 1; j < movable.length; j++) {
        if (band(movable[i]) !== band(movable[j])) continue;
        const a = pos.get(movable[i].id);
        const b = pos.get(movable[j].id);
        [a.x, b.x] = [b.x, a.x];
        [a.y, b.y] = [b.y, a.y];
        const count = crossings(graph.edges, pos);
        if (count < best) {
          best = count;
          improved = true;
        } else {
          [a.x, b.x] = [b.x, a.x];
          [a.y, b.y] = [b.y, a.y];
        }
      }
    }
    if (!improved) break;
  }
}

// The default places are recomputed when nodes or links come or go; otherwise kept as they are.
function layout(graph, structureChanged) {
  if (structureChanged || graph.nodes.some((n) => !positions.has(n.id))) {
    const pos = place(barycentreOrder(graph));
    for (const [id, p] of pinned) {
      if (pos.has(id)) pos.set(id, { x: p.x, y: p.y });
    }
    untangle(graph, pos);
    positions.clear();
    for (const [id, p] of pos) positions.set(id, p);
  }
  const pos = new Map();
  for (const n of graph.nodes) {
    const p = pinned.get(n.id) ?? positions.get(n.id);
    pos.set(n.id, { x: p.x, y: p.y });
  }
  return pos;
}

function distanceToSegment(p, a, b) {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const len2 = dx * dx + dy * dy || 1;
  const t = Math.max(0, Math.min(1, ((p.x - a.x) * dx + (p.y - a.y) * dy) / len2));
  return Math.hypot(p.x - (a.x + t * dx), p.y - (a.y + t * dy));
}

function quadraticPoint(a, c, b, t) {
  const u = 1 - t;
  return { x: u * u * a.x + 2 * u * t * c.x + t * t * b.x, y: u * u * a.y + 2 * u * t * c.y + t * t * b.y };
}

// SVG path of a link: straight, or curved around the nodes a straight line would cross.
function route(edge, pos, nodes) {
  const a = pos.get(edge.from);
  const b = pos.get(edge.to);
  const others = nodes.filter((n) => n.id !== edge.from && n.id !== edge.to);
  const blocked = (point) => (n) => {
    const p = pos.get(n.id);
    return Math.hypot(point.x - p.x, point.y - p.y) < RADIUS[n.type] + CLEARANCE;
  };
  const crossed = others.filter((n) => distanceToSegment(pos.get(n.id), a, b) < RADIUS[n.type] + CLEARANCE);
  const straight = `M ${a.x} ${a.y} L ${b.x} ${b.y}`;
  if (crossed.length === 0) return straight;

  const len = Math.hypot(b.x - a.x, b.y - a.y) || 1;
  const normal = { x: -(b.y - a.y) / len, y: (b.x - a.x) / len };
  const mid = { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
  // Bend away from the side most of the crossed nodes are on.
  const side = crossed.reduce((sum, n) => sum + Math.sign((pos.get(n.id).x - mid.x) * normal.x + (pos.get(n.id).y - mid.y) * normal.y), 0);
  const preferred = side > 0 ? -1 : 1;
  let fallback = null;
  for (const bend of [0.15, 0.25, 0.35, 0.5]) {
    for (const sign of [preferred, -preferred]) {
      // The curve's apex is half way to the control point.
      const c = { x: mid.x + normal.x * sign * bend * len * 2, y: mid.y + normal.y * sign * bend * len * 2 };
      const path = `M ${a.x} ${a.y} Q ${c.x} ${c.y} ${b.x} ${b.y}`;
      fallback ??= path;
      let clear = true;
      for (let i = 1; i < 20 && clear; i++) {
        clear = !others.some(blocked(quadraticPoint(a, c, b, i / 20)));
      }
      if (clear) return path;
    }
  }
  return fallback;
}

function linkTitle(l) {
  const state = { connected: 'connected', disconnected: 'not connected', suspended: 'suspended (local site trunking)', protocol_mismatch: 'refused, the nodes run different protocol versions', never: 'never connected', unknown: 'state unknown, not reported since this service started' }[l.state] ?? l.state;
  const notes = l.state === 'unknown'
    ? []
    : [l.stale ? 'last known state' : null, l.remembered ? 'far end from an earlier match' : null].filter(Boolean);
  const what = l.kind === 'control' ? 'Connection to this control service' : l.detail;
  return `${what}: ${state}${notes.length ? ` (${notes.join(', ')})` : ''}`;
}

function nodeTitle(n) {
  if (n.type === 'control') return 'This control service';
  if (n.type === 'external') return `${n.label} (not a declared node)`;
  const state = { online: 'connected', offline: 'not connected', never: 'never connected' }[n.state];
  return `${n.label} (${n.key}): ${state}`;
}

// Render the graph into `container`. `onOpen(key)` is called when a node is clicked.
export function networkGraph(overview, { onOpen, onLayoutChange }) {
  const graph = model(overview);
  const structure = JSON.stringify([graph.nodes.map((n) => n.id), graph.edges.map((e) => [e.from, e.to])]);
  const pos = layout(graph, structure !== networkGraph.lastStructure);
  networkGraph.lastStructure = structure;

  const byId = new Map(graph.nodes.map((n) => [n.id, n]));
  // Per node, the links to redraw when it is dragged.
  const lines = new Map();
  const edgeLayer = svg('g', { class: 'g-edges' });
  for (const e of graph.edges) {
    const l = e.link;
    const cls = ['g-link', `g-link--${l.kind}`, `g-link--${l.state}`, l.stale ? 'g-link--stale' : null, l.remembered ? 'g-link--remembered' : null]
      .filter(Boolean)
      .join(' ');
    const d = route(e, pos, graph.nodes);
    const line = svg('path', { class: cls, d }, svg('title', {}, linkTitle(l)));
    // A wide transparent path makes thin links easy to hover.
    const hit = svg('path', { class: 'g-link-hit', d }, svg('title', {}, linkTitle(l)));
    edgeLayer.append(line, hit);
    const redraw = () => {
      const path = route(e, pos, graph.nodes);
      line.setAttribute('d', path);
      hit.setAttribute('d', path);
    };
    for (const id of [e.from, e.to]) {
      if (!lines.has(id)) lines.set(id, []);
      lines.get(id).push(redraw);
    }
  }

  const nodeLayer = svg('g', { class: 'g-nodes' });
  for (const n of graph.nodes) {
    const p = pos.get(n.id);
    const r = RADIUS[n.type];
    const shape = n.type === 'external'
      ? svg('rect', { class: 'g-shape', x: -r * 1.4, y: -r, width: r * 2.8, height: r * 2, rx: 6 })
      : svg('circle', { class: 'g-shape', r });
    const g = svg('g', {
      class: ['g-node', `g-node--${n.type}`, `g-node--${n.state}`, n.retired ? 'g-node--retired' : null, n.key ? 'g-node--link' : null].filter(Boolean).join(' '),
      transform: `translate(${p.x} ${p.y})`,
      'data-id': n.id,
    },
    svg('title', {}, nodeTitle(n)),
    shape,
    svg('text', { class: 'g-glyph', 'text-anchor': 'middle', dy: '0.35em' }, GLYPH[n.type]),
    svg('text', { class: 'g-label', 'text-anchor': 'middle', y: r + 16 }, n.label),
    n.ms ? svg('text', { class: `g-sublabel${n.ms.stale ? ' g-sublabel--stale' : ''}`, 'text-anchor': 'middle', y: r + 31 }, n.ms.text) : null);
    nodeLayer.append(g);
    makeDraggable(g, n, p, lines.get(n.id) ?? [], { onOpen, onLayoutChange, present: byId });
  }

  const xs = [...pos.values()].map((p) => p.x);
  const ys = [...pos.values()].map((p) => p.y);
  const pad = 90;
  let minX = Math.min(...xs) - pad;
  let minY = Math.min(...ys) - pad;
  let width = Math.max(...xs) - minX + pad;
  let height = Math.max(...ys) - minY + pad + 20;
  // A small network is drawn at its natural size, centred, rather than zoomed in.
  if (width < MIN_VIEW.width) {
    minX -= (MIN_VIEW.width - width) / 2;
    width = MIN_VIEW.width;
  }
  if (height < MIN_VIEW.height) {
    minY -= (MIN_VIEW.height - height) / 2;
    height = MIN_VIEW.height;
  }
  return svg('svg', {
    class: 'network-graph',
    viewBox: `${minX} ${minY} ${width} ${height}`,
    role: 'img',
    'aria-label': 'Network graph',
  }, edgeLayer, nodeLayer);
}
networkGraph.lastStructure = null;

let dragging = false;

export function isDragging() {
  return dragging;
}

function makeDraggable(g, node, p, attached, { onOpen, onLayoutChange, present }) {
  g.addEventListener('pointerdown', (down) => {
    if (down.button !== 0) return;
    const svgEl = g.ownerSVGElement;
    const toSvg = (ev) => {
      const pt = svgEl.createSVGPoint();
      pt.x = ev.clientX;
      pt.y = ev.clientY;
      return pt.matrixTransform(svgEl.getScreenCTM().inverse());
    };
    const start = toSvg(down);
    const origin = { x: p.x, y: p.y };
    let moved = false;
    dragging = true;
    g.setPointerCapture(down.pointerId);
    const move = (ev) => {
      const now = toSvg(ev);
      if (!moved && Math.hypot(now.x - start.x, now.y - start.y) < 4) return;
      moved = true;
      p.x = origin.x + now.x - start.x;
      p.y = origin.y + now.y - start.y;
      g.setAttribute('transform', `translate(${p.x} ${p.y})`);
      for (const redraw of attached) redraw();
    };
    const up = () => {
      g.removeEventListener('pointermove', move);
      g.removeEventListener('pointerup', up);
      g.removeEventListener('pointercancel', up);
      dragging = false;
      if (moved) {
        positions.set(node.id, { x: p.x, y: p.y });
        pinned.set(node.id, { x: p.x, y: p.y });
        savePinned(present);
        onLayoutChange?.();
      } else if (node.key) {
        onOpen(node.key);
      }
    };
    g.addEventListener('pointermove', move);
    g.addEventListener('pointerup', up);
    g.addEventListener('pointercancel', up);
  });
}

export function resetLayout() {
  pinned.clear();
  positions.clear();
  localStorage.removeItem(PINNED_KEY);
  networkGraph.lastStructure = null;
}

export function legend() {
  const line = (cls, text) => h('li', {}, h('span', { class: `swatch-line ${cls}` }), text);
  const dot = (cls, text) => h('li', {}, h('span', { class: `swatch-node ${cls}` }), text);
  const group = (title, ...items) => h('div', {}, h('p', { class: 'legend-title' }, title), h('ul', {}, items));
  return h('div', { class: 'graph-legend' },
    group('Nodes',
      dot('g-node--online', 'connected to this service'),
      dot('g-node--offline', 'not connected'),
      dot('g-node--never', 'never connected'),
      dot('g-node--external', 'external (not a declared node)')),
    group('Link type',
      line('g-link--control', 'link to this service'),
      line('g-link--brew', 'Brew'),
      line('g-link--netcom', 'Netcom')),
    group('Link state',
      line('g-link--connected', 'connected'),
      line('g-link--disconnected', 'not connected'),
      line('g-link--never', 'never connected'),
      line('g-link--unknown', 'state unknown (remembered link)'),
      line('g-link--stale', 'last known state (node offline)')));
}
