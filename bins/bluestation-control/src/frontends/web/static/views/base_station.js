// Base station: its connections (including the Brew link), the radios registered on it, and its
// ongoing calls.
import { connectivityPanel } from '../components/connectivity.js';
import { ago, callPhase, duration, yesNo } from '../components/format.js';
import { count, panel } from '../components/freshness.js';
import { table } from '../components/table.js';

const NO_DATA = { freshness: 'unknown', as_of_ms: null, data: [] };

function radiosTable(mses) {
  return table([
    { title: 'ISSI', value: (m) => String(m.issi), className: 'mono' },
    { title: 'Groups', value: (m) => (m.attached_groups.length ? m.attached_groups.join(', ') : '–') },
    { title: 'Authenticated', value: (m) => yesNo(m.authenticated) },
    { title: 'Air encryption', value: (m) => m.cipher ?? 'clear' },
    { title: 'Registered', value: (m) => ago(m.registered_unix_ms) },
  ], [...mses].sort((a, b) => a.issi - b.issi), 'No radios registered.');
}

function origin(c) {
  if (c.local_origin) return 'local';
  return c.mobile_terminated ? 'network (to local MS)' : 'network';
}

function slots(c) {
  const dl = c.dl_slots.join(',') || '–';
  const ul = c.ul_slots.join(',') || '–';
  return dl === ul ? `TS ${dl}` : `DL ${dl} / UL ${ul}`;
}

function callsTable(calls) {
  return table([
    { title: 'Call', value: (c) => String(c.call_id), className: 'mono' },
    { title: 'Type', value: (c) => `${c.kind.toLowerCase()}${c.duplex ? ', duplex' : ''}` },
    { title: 'Phase', value: (c) => callPhase(c.phase) },
    { title: 'From', value: (c) => (c.caller === 0 ? 'network' : String(c.caller)), className: 'mono' },
    { title: 'To', value: (c) => `${c.callee}${c.kind === 'Group' ? ' (group)' : ''}`, className: 'mono' },
    { title: 'Talking', value: (c) => (c.floor === null || c.floor === undefined ? '–' : String(c.floor)), className: 'mono' },
    { title: 'Origin', value: origin },
    { title: 'Timeslots', value: slots },
    { title: 'Encryption', value: (c) => [c.aie ?? 'clear', c.e2ee ? 'E2EE' : null].filter(Boolean).join(' + ') },
    { title: 'Duration', value: (c) => duration(Date.now() - c.started_unix_ms) },
  ], [...calls].sort((a, b) => a.started_unix_ms - b.started_unix_ms), 'No ongoing calls.');
}

export function sections(detail) {
  const bs = detail.kind?.type === 'base_station' ? detail.kind : null;
  const mses = bs?.mses ?? NO_DATA;
  const calls = bs?.calls ?? NO_DATA;
  return [
    connectivityPanel(detail),
    panel(['Registered radios', count(mses.data.length)], mses, radiosTable(mses.data)),
    panel(['Ongoing calls', count(calls.data.length)], calls, callsTable(calls.data)),
  ];
}
