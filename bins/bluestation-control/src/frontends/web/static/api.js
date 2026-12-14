// The only module that talks to the server. A 401 means the session ended: back to sign-in.

export class ApiError extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

async function request(method, path, body) {
  const init = { method, credentials: 'same-origin', headers: {} };
  if (method !== 'GET') {
    init.headers['Content-Type'] = 'application/json';
    init.body = JSON.stringify(body ?? {});
  }
  const resp = await fetch(`/api/v1${path}`, init);
  if (resp.status === 401) {
    // Come back to the same view after signing in again.
    sessionStorage.setItem('returnTo', window.location.hash);
    window.location.replace('/login');
    throw new ApiError(401, 'signed out');
  }
  const text = await resp.text();
  const data = text ? JSON.parse(text) : null;
  if (!resp.ok) {
    throw new ApiError(resp.status, data?.error ?? resp.statusText);
  }
  return data;
}

export const api = {
  me: () => request('GET', '/auth/me'),
  overview: () => request('GET', '/overview'),
  node: (key) => request('GET', `/nodes/${encodeURIComponent(key)}`),
  calls: () => request('GET', '/calls'),
  // `params`: URLSearchParams of the history filter; see parse_history_query on the server.
  history: (params) => request('GET', `/history?${params}`),
  historyFacets: () => request('GET', '/history/facets'),
  logout: () => request('POST', '/auth/logout'),
  provisioning: () => request('GET', '/provisioning'),
  // Closed set of dashboard actions; see WebAction on the server.
  action: (nodeKey, action) => request('POST', `/nodes/${encodeURIComponent(nodeKey)}/actions`, action),
  // Subscriber provisioning actions, sent by the server to the subscriber service managing it.
  provisioningAction: (action) => request('POST', '/provisioning/actions', action),
};
