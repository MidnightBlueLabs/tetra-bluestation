// Subscriber provisioning pieces shared by the views: versions, a base station's sync badge,
// a subscriber service's role badge, and an MS's key badge. Versions come as
// { generation: '<16 hex digits>', revision }.
import { h } from './dom.js';

const SYNC = {
  in_sync: { text: 'in sync', note: 'applied the current provisioning' },
  behind: { text: 'behind', note: 'applied an older provisioning' },
  unknown: { text: 'unknown', note: 'no live state from the base station, or no provisioning to compare with' },
  not_provisioned: { text: 'not provisioned', note: 'uses no subscriber service: every radio and group is accepted' },
};

export function versionText(v) {
  return v ? `rev ${v.revision}` : '–';
}

export function versionTitle(v) {
  return v ? `generation ${v.generation}, revision ${v.revision}` : 'no version';
}

// `sync`: { state: in_sync | behind | unknown | not_provisioned, applied: version | null }.
export function syncBadge(sync) {
  const state = SYNC[sync?.state] ? sync.state : 'unknown';
  const { text, note } = SYNC[state];
  const title = [`Subscriber provisioning ${text}: ${note}`, sync?.applied ? `Applied ${versionTitle(sync.applied)}` : null]
    .filter(Boolean).join('\n');
  return h('span', { class: 'sync-badge', dataset: { sync: state }, title }, text);
}

// `role` of a subscriber service: source | conflict | unavailable.
const ROLE = {
  source: { text: 'source', note: 'the provisioning shown is mirrored from, and edited at, this subscriber service' },
  conflict: { text: 'conflict', note: 'one of several connected subscriber services offering the provisioning: it must be managed at exactly one, so none is shown' },
  unavailable: { text: 'unavailable', note: 'not connected, or does not offer the subscriber provisioning to this control service' },
};

export function roleBadge(role) {
  const state = ROLE[role] ? role : 'unavailable';
  const { text, note } = ROLE[state];
  return h('span', { class: 'sync-badge', dataset: { sync: state }, title: `Subscriber service ${text}: ${note}` }, text);
}

// Whether an MS has an authentication key K; the key itself never reaches the dashboard.
export function keyBadge(hasKey) {
  return h('span', {
    class: 'key-badge',
    dataset: { key: hasKey ? 'set' : 'none' },
    title: hasKey ? 'An authentication key K is provisioned: the MS must authenticate' : 'No authentication key: the MS registers without authentication',
  }, hasKey ? 'key set' : 'no key');
}
