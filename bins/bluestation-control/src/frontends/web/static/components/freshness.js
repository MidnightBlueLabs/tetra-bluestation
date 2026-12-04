// Panel that shows how current its data is. CSS themes it through `data-freshness`
// (live | stale | unknown); stale data carries an "as of" badge. `title` is text or nodes.
import { h } from './dom.js';
import { dateTime } from './format.js';

const LABELS = { live: null, stale: 'stale', unknown: 'no data' };

export function panel(title, aspect, ...content) {
  const freshness = aspect?.freshness ?? 'unknown';
  const label = LABELS[freshness];
  const badge = label
    ? h('span', { class: 'badge' }, aspect?.as_of_ms && freshness === 'stale' ? `as of ${dateTime(aspect.as_of_ms)}` : label)
    : null;
  return h('section', { class: 'panel', dataset: { freshness } },
    h('header', { class: 'panel-head' }, h('h2', {}, title), badge),
    h('div', { class: 'panel-body' }, ...content));
}

// A panel without freshness, e.g. for data that is always current.
export function card(title, { hint, className, footer } = {}, ...content) {
  return h('section', { class: ['panel', className].filter(Boolean).join(' ') },
    h('header', { class: 'panel-head' }, h('h2', {}, title), hint ? h('span', { class: 'hint' }, hint) : null),
    h('div', { class: 'panel-body' }, ...content),
    footer ? h('footer', { class: 'panel-foot' }, footer) : null);
}

// A count next to a panel title.
export function count(n) {
  return h('span', { class: 'count' }, String(n));
}
