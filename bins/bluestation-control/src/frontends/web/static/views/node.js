// `#/nodes/<key>`: keeps the node's detail loaded, and renders the shared header plus the
// sections of the view for the node's type.
import { placeholder } from '../components/dom.js';
import { nodeHeader } from '../components/node_header.js';
import { store } from '../store.js';
import { viewFor } from './registry.js';

// Re-render this often even without changes, so durations and freshness stay current.
const TICK_MS = 5000;

export function render(container, ctx, key) {
  const unwatch = store.watchNode(key);
  // Re-render only when the data changed or on a tick, so clicks are not lost to a rebuild.
  let shown = null;
  const draw = (force = false) => {
    const { nodes, missing } = store.get();
    const detail = nodes.get(key);
    const current = detail ? JSON.stringify(detail) : `missing:${missing.has(key)}`;
    if (!force && current === shown) return;
    shown = current;
    if (detail) {
      container.replaceChildren(nodeHeader(detail), ...viewFor(detail.summary.node_type).sections(detail, ctx));
    } else {
      container.replaceChildren(placeholder(missing.has(key) ? `Unknown node '${key}'.` : 'Loading…'));
    }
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
