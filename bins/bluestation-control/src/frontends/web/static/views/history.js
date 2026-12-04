// `#/history`: the stored event and command history, newest first, filtered by node and by
// type, in numbered pages. Filters and page live in the URL (`#/history?…`), so a reload or a
// bookmark keeps them. Unfrozen, the view re-reads its page as new rows are stored, so rows
// move down the pages; frozen, it reads only up to the newest row it had when frozen (`upto`),
// so the pages stay put.
import { api } from '../api.js';
import { h } from '../components/dom.js';
import { kindLabel, summary } from '../components/event_summary.js';
import { count } from '../components/freshness.js';
import { nodeHref } from '../router.js';
import { store } from '../store.js';

const DEFAULT_LIMIT = 100;
const MAX_LIMIT = 1000;
// The server commits writes in batches; give it that long before re-reading after a change.
const REFETCH_DELAY_MS = 1000;
const PERIODIC_REFRESH_MS = 15000;
const FACETS_MIN_INTERVAL_MS = 5000;
// Filter id of "rows without a node"; node keys are never empty.
const NO_NODE = '';
const CATEGORIES = {
  lifecycle: 'Lifecycle',
  telemetry: 'Telemetry',
  snapshot: 'Snapshots',
  command: 'Commands',
  alert: 'Alerts',
  auth: 'Dashboard sign-ins',
};

const timeFormat = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit', hourCycle: 'h23' });
const dateFormat = new Intl.DateTimeFormat(undefined, { year: 'numeric', month: 'short', day: 'numeric' });

function parseLimit(text) {
  const n = Number(String(text).trim());
  return Number.isInteger(n) && n >= 1 && n <= MAX_LIMIT ? n : null;
}

function readUrl() {
  const p = new URLSearchParams(window.location.hash.split('?')[1] ?? '');
  const page = Number.parseInt(p.get('page') ?? '', 10);
  let nodes = null;
  if (p.get('nodes') === 'list') {
    nodes = new Set(p.getAll('node').filter(Boolean));
    if (p.get('no_node') === '1') nodes.add(NO_NODE);
  }
  return {
    nodes,
    types: p.get('types') === 'list' ? new Set(p.getAll('type').filter((t) => /^[^:]+:.+$/.test(t))) : null,
    limit: parseLimit(p.get('limit') ?? '') ?? DEFAULT_LIMIT,
    page: page >= 1 ? page : 1,
    upto: /^\d+\.\d+$/.test(p.get('upto') ?? '') ? p.get('upto') : null,
  };
}

// The filter as query parameters, for the URL (with `page`) and the API (with `offset`).
function filterParams(state) {
  const p = new URLSearchParams();
  if (state.nodes) {
    p.set('nodes', 'list');
    for (const id of state.nodes) {
      if (id === NO_NODE) p.set('no_node', '1');
      else p.append('node', id);
    }
  }
  if (state.types) {
    p.set('types', 'list');
    for (const t of state.types) p.append('type', t);
  }
  p.set('limit', String(state.limit));
  if (state.upto) p.set('upto', state.upto);
  return p;
}

function markOf(head) {
  return `${head.event_seq}.${head.command_row}`;
}

// The page has rows newer than the frozen mark.
function newerThan(head, upto) {
  const [seq, row] = upto.split('.').map(Number);
  return head.event_seq > seq || head.command_row > row;
}

function timeCell(ts) {
  const d = new Date(ts);
  return h('span', { class: 'history-time', title: d.toISOString() },
    h('span', { class: 'mono' }, `${timeFormat.format(d)}.${String(ts % 1000).padStart(3, '0')}`),
    h('span', { class: 'history-date' }, dateFormat.format(d)));
}

export function render(container) {
  const state = readUrl();
  let facets = null;
  let facetsLoadedAt = 0;
  let result = null;
  let error = null;
  let request = 0;
  let inFlight = false;
  let again = false;
  // Set when the view is left; replies arriving later must not touch the page or the URL.
  let disposed = false;
  let timer = null;
  let shownResults = null;
  const expanded = new Set();

  // --- Static parts, built once so focus and scroll positions survive updates ---

  const freeze = h('input', { type: 'checkbox', id: 'history-freeze' });
  const refresh = h('button', { type: 'button', class: 'button' }, 'Refresh');
  const subtitle = h('p', { class: 'page-subtitle' });
  const limitInput = h('input', {
    type: 'text', inputmode: 'numeric', class: 'input-sm', size: 5, maxlength: 4, value: String(state.limit),
    'aria-label': 'Rows per page', title: `1 to ${MAX_LIMIT}`,
  });
  const totalCount = h('span', {});
  const notice = h('div', { class: 'history-notice', role: 'status', hidden: true });
  const results = h('div', { class: 'history-results' });
  const pager = h('div', {});
  const nodeList = h('div', { class: 'filter-list' });
  const typeList = h('div', { class: 'filter-list' });
  const checks = { nodes: new Map(), types: new Map(), categories: new Map() };

  const filterGroup = (id, title, list, onAll, onNone) => h('div', { class: 'filter-group', role: 'group', 'aria-labelledby': id },
    h('div', { class: 'filter-head' },
      h('h3', { id }, title),
      h('span', { class: 'filter-actions' },
        h('button', { type: 'button', class: 'link-button', onclick: onAll }, 'All'),
        h('button', { type: 'button', class: 'link-button', onclick: onNone }, 'None'))),
    list);

  container.append(
    h('div', { class: 'page-head' },
      h('div', {}, h('h1', {}, 'Event history'), subtitle),
      h('label', { class: 'toggle', for: 'history-freeze', title: 'Stop showing newly stored rows, so pages stay put' },
        freeze, h('span', {}, 'Freeze')),
      refresh),
    h('div', { class: 'history-layout' },
      h('aside', { class: 'panel history-filters' },
        h('header', { class: 'panel-head' }, h('h2', {}, 'Filters')),
        h('div', { class: 'panel-body' },
          filterGroup('history-nodes', 'Nodes', nodeList, () => selectAll('nodes'), () => selectNone('nodes')),
          filterGroup('history-types', 'Event types', typeList, () => selectAll('types'), () => selectNone('types')))),
      h('section', { class: 'panel history-panel' },
        h('header', { class: 'panel-head' },
          h('h2', {}, 'Events', totalCount),
          h('label', { class: 'hint history-limit' }, 'Rows per page ', limitInput)),
        notice,
        h('div', { class: 'panel-body' }, results),
        h('footer', { class: 'panel-foot' }, pager))),
  );

  // --- Filter choices ---

  function nodeChoices() {
    const labels = new Map((store.get().overview?.nodes ?? []).map((n) => [n.key, n.label]));
    const keys = new Set([...labels.keys(), ...(facets?.nodes ?? []), ...[...(state.nodes ?? [])].filter((id) => id !== NO_NODE)]);
    const nodes = [...keys].map((key) => ({ id: key, label: labels.get(key) ?? key, key }))
      .sort((a, b) => a.label.localeCompare(b.label));
    return [...nodes, { id: NO_NODE, label: '[none]', note: 'sign-ins, service events' }];
  }

  // Types by category, in display order.
  function typeChoices() {
    const ids = new Set([...(facets?.types ?? []).map(([c, k]) => `${c}:${k}`), ...(state.types ?? [])]);
    const byCategory = new Map();
    for (const id of [...ids].sort()) {
      const [category, kind] = [id.slice(0, id.indexOf(':')), id.slice(id.indexOf(':') + 1)];
      if (!byCategory.has(category)) byCategory.set(category, []);
      byCategory.get(category).push({ id, kind });
    }
    const order = Object.keys(CATEGORIES);
    const rank = (c) => (order.includes(c) ? order.indexOf(c) : order.length);
    return [...byCategory.entries()].sort(([a], [b]) => rank(a) - rank(b) || a.localeCompare(b));
  }

  const allIds = (kind) => (kind === 'nodes' ? nodeChoices().map((n) => n.id) : typeChoices().flatMap(([, kinds]) => kinds.map((k) => k.id)));
  const isSelected = (kind, id) => state[kind] === null || state[kind].has(id);

  function check(map, id, kind, ...label) {
    const input = h('input', { type: 'checkbox', onchange: (e) => setSelected(kind, [id], e.target.checked) });
    map.set(id, input);
    return h('label', { class: 'check' }, input, ...label);
  }

  function renderFilters() {
    checks.nodes.clear();
    checks.types.clear();
    checks.categories.clear();
    nodeList.replaceChildren(...nodeChoices().map((n) => check(checks.nodes, n.id, 'nodes',
      h('span', { class: 'check-label' }, n.label),
      n.key && n.key !== n.label ? h('span', { class: 'check-note mono' }, n.key) : null,
      n.note ? h('span', { class: 'check-note' }, n.note) : null)));

    const groups = typeChoices();
    typeList.replaceChildren(...(groups.length === 0
      ? [h('p', { class: 'empty' }, facets ? 'No history stored yet.' : 'Loading…')]
      : groups.map(([category, kinds]) => {
        const all = h('input', {
          type: 'checkbox',
          onchange: () => setSelected('types', kinds.map((k) => k.id), !kinds.every((k) => isSelected('types', k.id))),
        });
        checks.categories.set(category, { input: all, ids: kinds.map((k) => k.id) });
        return h('div', { class: 'filter-category' },
          h('label', { class: 'check check--group' }, all,
            h('span', { class: 'tag', dataset: { category } }, CATEGORIES[category] ?? category)),
          h('div', { class: 'filter-sub' }, kinds.map((k) => check(checks.types, k.id, 'types',
            h('span', { class: 'check-label' }, kindLabel(k.kind))))));
      })));
    syncChecks();
  }

  function syncChecks() {
    for (const [id, input] of checks.nodes) input.checked = isSelected('nodes', id);
    for (const [id, input] of checks.types) input.checked = isSelected('types', id);
    for (const { input, ids } of checks.categories.values()) {
      const n = ids.filter((id) => isSelected('types', id)).length;
      input.checked = n === ids.length;
      input.indeterminate = n > 0 && n < ids.length;
    }
    freeze.checked = state.upto !== null;
  }

  // --- State changes ---

  function writeUrl() {
    const p = filterParams(state);
    if (state.page > 1) p.set('page', String(state.page));
    // replaceState does not fire hashchange, so the router leaves the view alone.
    window.history.replaceState(null, '', `#/history?${p}`);
  }

  function changed({ resetPage = true } = {}) {
    if (resetPage) state.page = 1;
    writeUrl();
    syncChecks();
    load();
  }

  function setSelected(kind, ids, on) {
    const all = allIds(kind);
    const set = state[kind] ?? new Set(all);
    for (const id of ids) {
      if (on) set.add(id);
      else set.delete(id);
    }
    // Everything ticked means "all", which also takes in nodes and types that appear later.
    state[kind] = all.every((id) => set.has(id)) ? null : set;
    changed();
  }

  function selectAll(kind) {
    state[kind] = null;
    changed();
  }

  function selectNone(kind) {
    state[kind] = new Set();
    changed();
  }

  freeze.addEventListener('change', () => {
    if (freeze.checked && !result) {
      freeze.checked = false;
      return;
    }
    state.upto = freeze.checked ? markOf(result.head) : null;
    changed({ resetPage: false });
  });

  refresh.addEventListener('click', () => {
    loadFacets(true);
    load();
  });

  limitInput.addEventListener('change', () => {
    const limit = parseLimit(limitInput.value);
    limitInput.setAttribute('aria-invalid', String(limit === null));
    if (limit === null) return;
    // Stay on the page with the first row shown so far.
    state.page = Math.floor(((state.page - 1) * state.limit) / limit) + 1;
    state.limit = limit;
    changed({ resetPage: false });
  });
  limitInput.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') limitInput.dispatchEvent(new Event('change'));
  });

  function goTo(page) {
    state.page = page;
    changed({ resetPage: false });
  }

  // --- Reading ---

  async function loadFacets(force = false) {
    if (!force && Date.now() - facetsLoadedAt < FACETS_MIN_INTERVAL_MS) return;
    facetsLoadedAt = Date.now();
    try {
      const loaded = await api.historyFacets();
      if (disposed) return;
      facets = loaded;
      renderFilters();
    } catch (err) {
      console.warn('history facets failed', err);
    }
  }

  function schedule(delay) {
    if (timer) return;
    timer = setTimeout(() => {
      timer = null;
      load();
    }, delay);
  }

  // At most one read is in flight; asking again meanwhile reads once more when it is done, so a
  // slow server is never sent a pile of requests. A result for an outdated request is dropped.
  function load() {
    request += 1;
    if (inFlight) {
      again = true;
      return;
    }
    read();
  }

  async function read() {
    const id = request;
    inFlight = true;
    try {
      if (state.nodes?.size === 0 || state.types?.size === 0) {
        result = null;
        error = null;
        renderResults();
        return;
      }
      const params = filterParams(state);
      params.set('offset', String((state.page - 1) * state.limit));
      let page = null;
      try {
        page = await api.history(params);
        if (disposed || id !== request) return;
        error = null;
      } catch (err) {
        if (disposed || id !== request) return;
        error = err.message;
      }
      if (page) {
        const pages = Math.max(1, Math.ceil(page.total / state.limit));
        if (state.page > pages) {
          state.page = pages;
          writeUrl();
          load();
          return;
        }
        result = page;
        // A node or type seen for the first time: offer it as a filter.
        const types = new Set((facets?.types ?? []).map(([c, k]) => `${c}:${k}`));
        const nodes = new Set(facets?.nodes ?? []);
        if (page.rows.some((r) => !types.has(`${r.category}:${r.kind}`) || (r.node && !nodes.has(r.node)))) loadFacets();
      }
      renderResults();
    } finally {
      inFlight = false;
      if (!disposed && (again || id !== request)) {
        again = false;
        read();
      }
    }
  }

  // --- Results ---

  function nodeCell(row, labels) {
    if (!row.node) return h('span', { class: 'muted', title: 'Not tied to a node' }, '—');
    return h('a', { href: nodeHref(row.node), title: row.node }, labels.get(row.node) ?? row.node);
  }

  function detailCell(row) {
    const id = `${row.source}:${row.id}`;
    const details = h('details', { open: expanded.has(id) },
      h('summary', {}, summary(row)),
      h('pre', { class: 'history-json' }, JSON.stringify(row.payload, null, 2)));
    details.addEventListener('toggle', () => (details.open ? expanded.add(id) : expanded.delete(id)));
    return details;
  }

  function table(rows) {
    const labels = new Map((store.get().overview?.nodes ?? []).map((n) => [n.key, n.label]));
    return h('table', { class: 'data history-table' },
      h('thead', {}, h('tr', {},
        h('th', { scope: 'col' }, 'Time'), h('th', { scope: 'col' }, 'Node'),
        h('th', { scope: 'col' }, 'Type'), h('th', { scope: 'col' }, 'Details'))),
      h('tbody', {}, rows.map((row) => h('tr', {},
        h('td', {}, timeCell(row.ts_ms)),
        h('td', {}, nodeCell(row, labels)),
        h('td', { class: 'history-type' }, h('span', { class: 'tag', dataset: { category: row.category } }, row.category), ' ', kindLabel(row.kind)),
        h('td', { class: 'history-detail' }, detailCell(row))))));
  }

  function pageButton(page, label, current, disabled = false, ariaLabel = null) {
    return h('button', {
      type: 'button',
      class: current ? 'pager-button active' : 'pager-button',
      disabled: disabled || current,
      'aria-current': current ? 'page' : null,
      'aria-label': ariaLabel,
      onclick: () => goTo(page),
    }, label);
  }

  function renderPager() {
    if (!result || result.total === 0) {
      pager.replaceChildren();
      return;
    }
    const pages = Math.max(1, Math.ceil(result.total / state.limit));
    const p = state.page;
    const numbers = [...new Set([1, p - 2, p - 1, p, p + 1, p + 2, pages])].filter((n) => n >= 1 && n <= pages).sort((a, b) => a - b);
    const buttons = [];
    numbers.forEach((n, i) => {
      if (i > 0 && n - numbers[i - 1] > 1) buttons.push(h('span', { class: 'pager-gap', 'aria-hidden': 'true' }, '…'));
      buttons.push(pageButton(n, String(n), n === p, false, `Page ${n}`));
    });
    const first = (p - 1) * state.limit + 1;
    const last = Math.min(p * state.limit, result.total);
    pager.replaceChildren(h('nav', { class: 'pager', 'aria-label': 'Pages' },
      h('span', { class: 'pager-range' }, `Rows ${first.toLocaleString()}–${last.toLocaleString()} of ${result.total.toLocaleString()}`),
      h('span', { class: 'spacer' }),
      pageButton(p - 1, '‹ Newer', false, p <= 1, 'Newer page'),
      ...buttons,
      pageButton(p + 1, 'Older ›', false, p >= pages, 'Older page')));
  }

  function renderNotice() {
    const behind = Boolean(state.upto && result && newerThan(result.head, state.upto));
    if (notice.hidden === !behind) return;
    notice.replaceChildren(...(behind ? [
      h('span', {}, 'Newer events have been stored since you froze this view.'),
      h('button', { type: 'button', class: 'link-button', onclick: () => { freeze.checked = false; freeze.dispatchEvent(new Event('change')); } }, 'Show them'),
    ] : []));
    notice.hidden = !behind;
  }

  function renderResults() {
    const nothing = state.nodes?.size === 0 || state.types?.size === 0;
    subtitle.textContent = state.upto
      ? 'Frozen: newly stored events and commands are not shown.'
      : 'Stored events and commands, newest first. New rows appear as they are stored.';
    renderNotice();
    // Rebuild only when what is shown changed; a frozen view's re-reads change only `head`.
    const shown = JSON.stringify([result?.rows, result?.total, error, nothing, state.page, state.limit]);
    if (shown === shownResults) return;
    shownResults = shown;

    totalCount.replaceChildren(result && !nothing ? count(result.total.toLocaleString()) : '');

    if (nothing) {
      results.replaceChildren(h('p', { class: 'empty' }, 'Select at least one node and one event type.'));
    } else if (error) {
      results.replaceChildren(h('p', { class: 'form-error' }, `Could not read the history: ${error}`));
    } else if (!result) {
      results.replaceChildren(h('p', { class: 'placeholder' }, 'Loading…'));
    } else if (result.rows.length === 0) {
      results.replaceChildren(h('p', { class: 'empty' }, 'No events match these filters.'));
    } else {
      results.replaceChildren(table(result.rows));
    }
    renderPager();
  }

  // --- Start ---

  writeUrl();
  renderFilters();
  renderResults();
  loadFacets(true);
  load();
  // Follow what is stored. A frozen view reads the same rows again, but learns from `head`
  // that newer ones exist.
  const unwatch = store.watchHistory(() => schedule(REFETCH_DELAY_MS));
  // Node labels come from the overview, which may arrive after the first render.
  let labelsShown = null;
  const unsubscribe = store.subscribe((s) => {
    const labels = JSON.stringify((s.overview?.nodes ?? []).map((n) => [n.key, n.label]));
    if (labels === labelsShown) return;
    labelsShown = labels;
    renderFilters();
    shownResults = null;
    renderResults();
  });
  const periodic = setInterval(() => {
    if (!window.getSelection()?.toString()) load();
  }, PERIODIC_REFRESH_MS);
  return () => {
    disposed = true;
    clearTimeout(timer);
    clearInterval(periodic);
    unsubscribe();
    unwatch();
  };
}
