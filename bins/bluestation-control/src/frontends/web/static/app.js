// Dashboard shell: top bar with the network status, live sidebar of nodes, and the routed main view.
import { api } from './api.js';
import { h } from './components/dom.js';
import { liveMsCount, status } from './components/format.js';
import { nodeHealth } from './components/health.js';
import { renderNetworkStatus } from './components/network_status.js';
import { nodeHref, route, start } from './router.js';
import { store } from './store.js';
import { GROUPS } from './views/registry.js';
import * as overview from './views/overview.js';
import * as node from './views/node.js';
import * as history from './views/history.js';
import * as calls from './views/calls.js';
import * as provisioning from './views/provisioning.js';

const STREAM_TEXT = { connecting: 'connecting…', live: 'live', reconnecting: 'reconnecting…' };

// Rebuilding the DOM can swallow a click in progress, so only re-render on visible changes.
let sidebarShown = null;

function renderSidebar(sidebar) {
  const overview = store.get().overview;
  const nodes = overview?.nodes ?? [];
  const current = window.location.hash;
  const health = new Map(nodes.map((n) => [n.key, nodeHealth(overview, n)]));
  const shown = JSON.stringify([current, nodes.map((n) => [n.key, n.label, n.node_type, n.status, liveMsCount(n), health.get(n.key)])]);
  if (shown === sidebarShown) return;
  sidebarShown = shown;
  const known = new Set(GROUPS.map((g) => g.type).filter(Boolean));
  const groups = GROUPS.map((group) => {
    const members = nodes.filter((n) => (group.type ? n.node_type === group.type : !known.has(n.node_type)));
    if (members.length === 0 && !group.type) return null;
    const online = members.filter((n) => n.status.state === 'online').length;
    return h('section', { class: 'nav-group' },
      h('h2', { class: 'nav-heading' }, group.title,
        h('span', { class: 'count', title: `${online} of ${members.length} online` }, `${online}/${members.length}`)),
      members.length === 0
        ? h('p', { class: 'empty' }, 'None declared')
        : h('ul', {}, members.map((n) => {
          const href = nodeHref(n.key);
          const st = status(n.status);
          const { dot, problems } = health.get(n.key);
          const ms = liveMsCount(n);
          return h('li', {},
            h('a', {
              href,
              class: href === current ? 'nav-item status active' : 'nav-item status',
              dataset: { status: dot },
              title: [`${n.key} — ${st.text}`, ...problems].join('\n'),
              'aria-current': href === current ? 'page' : null,
            },
            h('span', { class: 'nav-label' }, n.label),
            ms === null ? null : h('span', { class: 'nav-meta', title: 'Registered MSes' }, String(ms))));
        })));
  });
  const overviewActive = current === '#/' || current === '';
  const historyActive = current.startsWith('#/history');
  const callsActive = current.startsWith('#/calls');
  const provisioningActive = current.startsWith('#/provisioning');
  sidebar.replaceChildren(
    h('a', { href: '#/', class: overviewActive ? 'nav-item active' : 'nav-item', 'aria-current': overviewActive ? 'page' : null },
      h('span', { class: 'nav-label' }, 'Network overview')),
    h('a', { href: '#/calls', class: callsActive ? 'nav-item active' : 'nav-item', 'aria-current': callsActive ? 'page' : null },
      h('span', { class: 'nav-label' }, 'Call overview')),
    h('a', { href: '#/provisioning', class: provisioningActive ? 'nav-item active' : 'nav-item', 'aria-current': provisioningActive ? 'page' : null },
      h('span', { class: 'nav-label' }, 'Subscribers and groups')),
    h('a', { href: '#/history', class: historyActive ? 'nav-item active' : 'nav-item', 'aria-current': historyActive ? 'page' : null },
      h('span', { class: 'nav-label' }, 'Event history')),
    ...groups.filter(Boolean),
  );
}

function renderStream(indicator) {
  const s = store.get().stream;
  indicator.textContent = STREAM_TEXT[s] ?? s;
  indicator.dataset.stream = s;
}

async function main() {
  const me = await api.me();
  document.getElementById('user').textContent = me.username;
  document.getElementById('user-initial').textContent = me.username.slice(0, 1).toUpperCase();
  document.getElementById('logout').addEventListener('click', async () => {
    try {
      await api.logout();
    } finally {
      window.location.replace('/login');
    }
  });

  const sidebar = document.getElementById('sidebar');
  const indicator = document.getElementById('stream');
  const networkStatus = document.getElementById('network-status');
  store.subscribe(() => {
    renderSidebar(sidebar);
    renderStream(indicator);
    renderNetworkStatus(networkStatus, store.get().overview);
  });
  // On narrow screens the sidebar is a drawer, closed again by navigating.
  const toggle = document.getElementById('nav-toggle');
  const setDrawer = (open) => {
    document.body.classList.toggle('nav-open', open);
    toggle.setAttribute('aria-expanded', String(open));
  };
  toggle.addEventListener('click', () => setDrawer(!document.body.classList.contains('nav-open')));
  window.addEventListener('hashchange', () => {
    setDrawer(false);
    renderSidebar(sidebar);
  });
  renderSidebar(sidebar);
  store.start();

  route(/^\/$/, overview.render);
  route(/^\/nodes\/([^/]+)$/, node.render);
  route(/^\/history(?:\?.*)?$/, history.render);
  route(/^\/calls(?:\?.*)?$/, calls.render);
  route(/^\/provisioning(?:\?.*)?$/, provisioning.render);
  start(document.getElementById('view'), { api, store });
}

main();
