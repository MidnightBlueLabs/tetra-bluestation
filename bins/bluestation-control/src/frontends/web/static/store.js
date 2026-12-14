// Client-side data. Views read from here and subscribe to changes; they never fetch or open
// sockets themselves.
//
// The server is the only place where node state is computed. The event stream is used as a
// change notification: an event for something on screen makes the store re-read that view
// (debounced). After (re)subscribing, everything watched is re-read, so nothing is missed.

import { api } from './api.js';

const REFETCH_DELAY_MS = 250;
const PERIODIC_REFRESH_MS = 15000;
// Events that change the links in the overview, and with them the sidebar dots.
const LINK_EVENTS = new Set(['endpoint_state_changed', 'inbound_session_changed']);
// Telemetry and snapshots the call overview is built from.
const CALL_TELEMETRY = new Set(['CallStarted', 'CallUpdated', 'CallEnded', 'MsRegistration', 'MsDeregistration', 'MsGroupAttach', 'MsGroupDetach']);
const CALL_SNAPSHOTS = new Set(['calls', 'mses']);
// Notifications that change the subscriber provisioning, its CCKs or a base station's sync badge.
const PROVISIONING_EVENTS = new Set(['provisioning_changed', 'ccks_changed', 'provisioning_applied']);
const RECONNECT_MIN_MS = 1000;
const RECONNECT_MAX_MS = 30000;

const state = {
  overview: null,
  calls: null, // call overview, while watched
  provisioning: null, // subscriber provisioning, while watched
  nodes: new Map(), // key -> node detail, for watched nodes only
  missing: new Set(), // watched keys the server does not know
  stream: 'connecting', // connecting | live | reconnecting
};

const listeners = new Set();
const watched = new Map(); // key -> number of watchers
let callWatchers = 0;
let provisioningWatchers = 0;
const historyListeners = new Set(); // called on anything that may change the stored history
const timers = new Map(); // target -> debounce timer
const inFlight = new Map(); // target -> { again: bool }
let socket = null;
let reconnectDelay = RECONNECT_MIN_MS;

function notify() {
  for (const listener of listeners) listener(state);
}

function topics() {
  const history = historyListeners.size > 0 ? ['history'] : [];
  const calls = callWatchers > 0 ? ['calls'] : [];
  const provisioning = provisioningWatchers > 0 ? ['provisioning'] : [];
  return ['overview', ...calls, ...provisioning, ...history, ...[...watched.keys()].map((key) => `node:${key}`)];
}

function changesProvisioning(event) {
  if (PROVISIONING_EVENTS.has(event.kind)) return true;
  return event.kind === 'telemetry' && Object.keys(event.data?.event ?? {})[0] === 'SubscriberProvisioning';
}

function affectsCalls(event) {
  if (event.kind.startsWith('node_')) return true;
  if (event.kind === 'telemetry') return CALL_TELEMETRY.has(Object.keys(event.data?.event ?? {})[0]);
  if (event.kind === 'snapshot') return CALL_SNAPSHOTS.has(event.data?.snapshot?.aspect);
  return false;
}

function notifyHistory() {
  for (const listener of historyListeners) listener();
}

async function fetchTarget(target) {
  const running = inFlight.get(target);
  if (running) {
    running.again = true;
    return;
  }
  const marker = { again: false };
  inFlight.set(target, marker);
  try {
    if (target === 'overview') {
      const overview = await api.overview();
      if (!state.overview || overview.seq >= state.overview.seq) state.overview = overview;
    } else if (target === 'calls') {
      const calls = await api.calls();
      if (callWatchers > 0 && (!state.calls || calls.seq >= state.calls.seq)) state.calls = calls;
    } else if (target === 'provisioning') {
      const provisioning = await api.provisioning();
      if (provisioningWatchers > 0 && (!state.provisioning || provisioning.seq >= state.provisioning.seq)) state.provisioning = provisioning;
    } else {
      const key = target.slice('node:'.length);
      const detail = await api.node(key);
      const current = state.nodes.get(key);
      if (watched.has(key) && (!current || detail.seq >= current.seq)) state.nodes.set(key, detail);
    }
    notify();
  } catch (err) {
    if (err.status === 404 && target.startsWith('node:')) {
      state.missing.add(target.slice('node:'.length));
      notify();
    }
    console.warn(`refresh of ${target} failed`, err);
  } finally {
    inFlight.delete(target);
    if (marker.again) schedule(target);
  }
}

function schedule(target) {
  if (timers.has(target)) return;
  timers.set(target, setTimeout(() => {
    timers.delete(target);
    fetchTarget(target);
  }, REFETCH_DELAY_MS));
}

function refreshAll() {
  schedule('overview');
  if (callWatchers > 0) schedule('calls');
  if (provisioningWatchers > 0) schedule('provisioning');
  for (const key of watched.keys()) schedule(`node:${key}`);
}

function sendTopics() {
  if (socket?.readyState === WebSocket.OPEN) {
    socket.send(JSON.stringify({ subscribe: topics() }));
  }
}

function onMessage(message) {
  const msg = JSON.parse(message.data);
  if (msg.type === 'subscribed') {
    state.stream = 'live';
    reconnectDelay = RECONNECT_MIN_MS;
    notify();
    refreshAll();
    notifyHistory();
  } else if (msg.type === 'resync') {
    refreshAll();
    notifyHistory();
  } else if (msg.type === 'event') {
    const event = msg.event;
    notifyHistory();
    if (event.kind.startsWith('node_') || event.kind === 'alert' || LINK_EVENTS.has(event.kind)) schedule('overview');
    if (callWatchers > 0 && affectsCalls(event)) schedule('calls');
    if (event.node && watched.has(event.node)) schedule(`node:${event.node}`);
    if (changesProvisioning(event)) {
      // Every base station's sync badge compares with the provisioning.
      schedule('overview');
      for (const key of watched.keys()) schedule(`node:${key}`);
    }
    if (provisioningWatchers > 0 && (changesProvisioning(event) || event.kind.startsWith('node_'))) schedule('provisioning');
  }
}

function connect() {
  const scheme = window.location.protocol === 'https:' ? 'wss' : 'ws';
  socket = new WebSocket(`${scheme}://${window.location.host}/api/v1/events`);
  socket.addEventListener('open', sendTopics);
  socket.addEventListener('message', onMessage);
  socket.addEventListener('close', () => {
    socket = null;
    state.stream = 'reconnecting';
    notify();
    // A closed stream may mean the session ended; the API sends us to sign-in if so.
    api.me().catch(() => {});
    setTimeout(connect, reconnectDelay);
    reconnectDelay = Math.min(reconnectDelay * 2, RECONNECT_MAX_MS);
  });
}

export const store = {
  get: () => state,

  subscribe(listener) {
    listeners.add(listener);
    return () => listeners.delete(listener);
  },

  start() {
    connect();
    schedule('overview');
    setInterval(refreshAll, PERIODIC_REFRESH_MS);
  },

  // Call `listener` whenever the stored history may have changed, while a view shows it. The
  // store does not hold history pages; the view reads them. Returns the unwatch function.
  watchHistory(listener) {
    historyListeners.add(listener);
    sendTopics();
    return () => {
      historyListeners.delete(listener);
      sendTopics();
    };
  },

  // Keep the call overview loaded and current while a view shows it. Returns the unwatch function.
  watchCalls() {
    callWatchers += 1;
    sendTopics();
    schedule('calls');
    return () => {
      callWatchers -= 1;
      if (callWatchers > 0) return;
      state.calls = null;
      sendTopics();
    };
  },

  // Keep the subscriber provisioning loaded and current while a view shows it. Returns the
  // unwatch function.
  watchProvisioning() {
    provisioningWatchers += 1;
    sendTopics();
    schedule('provisioning');
    return () => {
      provisioningWatchers -= 1;
      if (provisioningWatchers > 0) return;
      state.provisioning = null;
      sendTopics();
    };
  },

  // Re-read the subscriber provisioning, e.g. after an action changed it.
  refreshProvisioning() {
    if (provisioningWatchers > 0) schedule('provisioning');
  },

  // Keep a node's detail loaded and current while a view shows it. Returns the unwatch function.
  watchNode(key) {
    watched.set(key, (watched.get(key) ?? 0) + 1);
    sendTopics();
    schedule(`node:${key}`);
    return () => {
      const n = watched.get(key) - 1;
      if (n > 0) {
        watched.set(key, n);
        return;
      }
      watched.delete(key);
      state.nodes.delete(key);
      state.missing.delete(key);
      sendTopics();
    };
  },
};
