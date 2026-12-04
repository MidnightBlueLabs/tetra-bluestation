// `#/calls`: every ongoing call in the network. The server joins the calls the base stations
// report into network calls by kind and GSSI or called ISSI. The kind filter lives in the URL
// (`#/calls?kind=group`), so a reload or a bookmark keeps it.
import { h, placeholder } from '../components/dom.js';
import { callPhase, duration } from '../components/format.js';
import { card, count } from '../components/freshness.js';
import { table } from '../components/table.js';
import { nodeHref } from '../router.js';
import { store } from '../store.js';

// Re-render this often even without changes, so durations stay current.
const TICK_MS = 5000;
const KINDS = [['all', 'All'], ['individual', 'Individual'], ['group', 'Group']];
const FLAGS = {
  on: { glyph: '✓', text: 'yes' },
  off: { glyph: '✕', text: 'no' },
  mixed: { glyph: '⚠', text: 'WARN' },
};

function readKind() {
  const kind = new URLSearchParams(window.location.hash.split('?')[1] ?? '').get('kind');
  return KINDS.some(([k]) => k === kind) ? kind : 'all';
}

function nodeLink(node) {
  return node
    ? h('a', { href: nodeHref(node.key) }, node.label)
    : h('span', { class: 'muted', title: 'Not registered on any base station in this call' }, 'outside');
}

function party(p) {
  return h('span', { class: 'party' },
    h('span', { class: 'mono' }, p.issi === 0 ? 'network' : String(p.issi)), h('span', { class: 'muted' }, ' @ '), nodeLink(p.node));
}

function parties(call) {
  const p = call.parties;
  if (p.type === 'individual') {
    return h('div', { class: 'parties' },
      h('div', {}, h('span', { class: 'role' }, 'From'), party(p.initiator)),
      h('div', {}, h('span', { class: 'role' }, 'To'), party(p.peer)));
  }
  return h('div', { class: 'parties' },
    h('div', {}, h('span', { class: 'role' }, 'Speaker'), p.speaker ? party(p.speaker) : h('span', { class: 'muted' }, 'none')),
    p.listeners.map((l) => h('div', {},
      h('span', { class: 'role' }, 'Listening'),
      nodeLink(l.node),
      h('span', { class: 'muted' }, ': '),
      l.issis.length ? h('span', { class: 'mono' }, l.issis.join(', ')) : h('span', { class: 'muted' }, 'no attached radios'))));
}

// Yes / no / WARN for a crypto setting the base stations in a call should agree on. The
// tooltip lists what each base station reports.
function cryptoFlag(name, state, perLeg) {
  const flag = FLAGS[state] ?? FLAGS.mixed;
  const head = state === 'mixed' ? `${name}: base stations disagree` : `${name}: ${flag.text}`;
  return h('span', { class: 'crypto-flag', dataset: { state }, title: [head, ...perLeg].join('\n') },
    h('span', { 'aria-hidden': 'true' }, flag.glyph), flag.text);
}

function aieFlag(call) {
  const perLeg = call.legs.map((l) => `${l.node.label}: ${l.call.aie ?? 'clear'}`);
  const flag = cryptoFlag('Air interface encryption', call.aie, perLeg);
  return call.aie_alg ? [flag, h('span', { class: 'muted crypto-alg' }, call.aie_alg)] : flag;
}

function e2eeFlag(call) {
  const perLeg = call.legs.map((l) => `${l.node.label}: ${l.call.e2ee ? 'E2EE' : 'clear'}`);
  return cryptoFlag('End-to-end encryption', call.e2ee, perLeg);
}

function kindText(call) {
  const duplex = call.legs.some((l) => l.call.duplex);
  return call.kind === 'Group' ? 'group' : `individual${duplex ? ', duplex' : ''}`;
}

function callsTable(calls) {
  return table([
    { title: 'Type', value: kindText },
    { title: 'GSSI / called', value: (c) => String(c.ssi), className: 'mono' },
    { title: 'Parties', value: parties },
    { title: 'AIE', value: aieFlag },
    { title: 'E2EE', value: e2eeFlag },
    {
      title: 'Phase',
      value: (c) => [callPhase(c.phase), c.freshness === 'live' ? null : h('span', { class: 'badge', title: 'A base station in this call is not reporting live' }, 'stale')],
    },
    { title: 'Duration', value: (c) => (c.started_unix_ms ? duration(Date.now() - c.started_unix_ms) : '–'), className: 'num' },
  ], calls, 'No ongoing calls.');
}

function kindFilter(current, calls) {
  return h('nav', { class: 'segmented', 'aria-label': 'Call type' }, KINDS.map(([kind, label]) => {
    const n = kind === 'all' ? calls.length : calls.filter((c) => c.kind.toLowerCase() === kind).length;
    return h('a', {
      href: kind === 'all' ? '#/calls' : `#/calls?kind=${kind}`,
      class: kind === current ? 'segment active' : 'segment',
      'aria-current': kind === current ? 'page' : null,
    }, label, count(n));
  }));
}

export function render(container) {
  const kind = readKind();
  const unwatch = store.watchCalls();
  let shown = null;
  const draw = (force = false) => {
    const overview = store.get().calls;
    const current = JSON.stringify(overview);
    if (!force && current === shown) return;
    shown = current;
    const head = h('div', { class: 'page-head' },
      h('div', {},
        h('h1', {}, 'Call overview'),
        h('p', { class: 'page-subtitle' }, 'Ongoing calls across all base stations.')),
      overview ? kindFilter(kind, overview.calls) : null);
    if (!overview) {
      container.replaceChildren(head, placeholder('Loading…'));
      return;
    }
    const calls = kind === 'all' ? overview.calls : overview.calls.filter((c) => c.kind.toLowerCase() === kind);
    container.replaceChildren(head,
      card(['Ongoing calls', count(calls.length)], { hint: 'Base station calls with the same type and GSSI or called ISSI are one call' },
        callsTable(calls)));
  };
  const unsubscribe = store.subscribe(() => draw());
  // Timed redraws only refresh durations; skip them while the user is selecting text.
  const tick = setInterval(() => {
    if (!window.getSelection()?.toString()) draw(true);
  }, TICK_MS);
  draw();
  return () => {
    clearInterval(tick);
    unsubscribe();
    unwatch();
  };
}
