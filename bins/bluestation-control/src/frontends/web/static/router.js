// Hash router: `#/` is the overview, `#/nodes/<key>` a node view, `#/calls` the call overview,
// `#/provisioning` the subscriber provisioning (`?tab=` selects its tab).

const routes = [];

export function route(pattern, render) {
  routes.push({ pattern, render });
}

function match(path) {
  for (const { pattern, render } of routes) {
    const m = pattern.exec(path);
    if (m) {
      return { render, params: m.slice(1).map(decodeURIComponent) };
    }
  }
  return null;
}

export function start(container, ctx) {
  let cleanup = null;
  const navigate = () => {
    const path = window.location.hash.replace(/^#/, '') || '/';
    if (cleanup) {
      cleanup();
      cleanup = null;
    }
    container.replaceChildren();
    const found = match(path);
    if (found) {
      cleanup = found.render(container, ctx, ...found.params) ?? null;
    } else {
      window.location.hash = '#/';
    }
  };
  window.addEventListener('hashchange', navigate);
  navigate();
}

export function nodeHref(key) {
  return `#/nodes/${encodeURIComponent(key)}`;
}
