// Subscriber service: the subscriber provisioning mirrored from it, and its netcom connections
// (e.g. to this control service).
import { connectivityPanel } from '../components/connectivity.js';
import { h } from '../components/dom.js';
import { card } from '../components/freshness.js';
import { versionText, versionTitle } from '../components/provisioning.js';

function provisioningCard(kind) {
  const facts = kind?.provisioning
    ? [
      ['Version', h('span', { title: versionTitle(kind.provisioning) }, versionText(kind.provisioning))],
      ['MSes', String(kind.ms_count ?? '–')],
      ['CCKs', kind.cck_count === null || kind.cck_count === undefined ? 'not listed' : String(kind.cck_count)],
    ]
    : null;
  return card('Subscribers and groups', { hint: h('a', { href: '#/provisioning' }, 'Manage') },
    facts
      ? h('dl', { class: 'facts facts--inline' }, facts.map(([k, v]) => h('div', {}, h('dt', {}, k), h('dd', {}, v))))
      : h('p', { class: 'empty' }, 'Not retrieved from this subscriber service.'));
}

export function sections(detail) {
  const kind = detail.kind?.type === 'subscriber_service' ? detail.kind : null;
  return [provisioningCard(kind), connectivityPanel(detail)];
}
