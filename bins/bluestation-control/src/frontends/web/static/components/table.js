// Table from column definitions: [{ title, value: (row) => string | Node, className? }].
import { h } from './dom.js';

export function table(columns, rows, empty = 'None') {
  if (rows.length === 0) {
    return h('p', { class: 'empty' }, empty);
  }
  return h('table', { class: 'data' },
    h('thead', {}, h('tr', {}, columns.map((c) => h('th', { class: c.className, scope: 'col' }, c.title)))),
    h('tbody', {}, rows.map((row) =>
      h('tr', {}, columns.map((c) => h('td', { class: c.className }, c.value(row)))))),
  );
}
