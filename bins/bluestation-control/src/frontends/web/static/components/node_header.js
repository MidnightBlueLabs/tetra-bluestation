// Title block shared by all node views: name, status, and how the node is connected to us.
import { h } from './dom.js';
import { ago, dateTime, duration, nodeTypeName, status } from './format.js';
import { syncBadge } from './provisioning.js';

export function nodeHeader(detail) {
  const s = detail.summary;
  const st = status(s.status);
  const facts = [
    ['Node', h('span', { class: 'mono' }, s.key)],
    ['Type', nodeTypeName(s.node_type)],
    ['Version', s.version ? h('span', { class: 'mono' }, s.version) : '–'],
  ];
  if (s.status.state === 'online') {
    facts.push(
      ['Address', s.peer ? h('span', { class: 'mono' }, s.peer) : '–'],
      ['Connected', `${dateTime(s.connected_ms)} (${duration(Date.now() - s.connected_ms)})`],
    );
  } else {
    facts.push(['Last seen', s.last_seen_ms ? `${dateTime(s.last_seen_ms)} (${ago(s.last_seen_ms)})` : 'never']);
  }
  if (s.provisioning) {
    facts.push(['Subscriber provisioning', h('a', { href: '#/provisioning', class: 'plain-link' }, syncBadge(s.provisioning))]);
  }
  const uptime = detail.system?.data?.uptime_s;
  if (uptime !== undefined && detail.system.freshness === 'live') {
    facts.push(['Uptime', duration(uptime * 1000)]);
  }
  return h('header', { class: 'node-header' },
    h('nav', { class: 'crumbs', 'aria-label': 'Breadcrumb' },
      h('a', { href: '#/' }, 'Network overview'), h('span', { 'aria-hidden': 'true' }, '/'), h('span', {}, nodeTypeName(s.node_type))),
    h('div', { class: 'page-head' },
      h('div', {},
        h('h1', {}, s.label,
          h('span', { class: 'status pill', dataset: { status: st.dot } }, st.text),
          s.origin === 'retired' ? h('span', { class: 'pill' }, 'retired') : null))),
    h('dl', { class: 'facts' }, facts.map(([k, v]) => h('div', {}, h('dt', {}, k), h('dd', {}, v)))),
  );
}
