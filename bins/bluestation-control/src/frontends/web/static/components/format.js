// Display formatting shared by the views.

export function dateTime(ms) {
  return ms ? new Date(ms).toLocaleString() : '–';
}

export function duration(ms) {
  if (ms === null || ms === undefined || ms < 0) return '–';
  const s = Math.floor(ms / 1000);
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  if (d > 0) return `${d}d ${h}h`;
  if (h > 0) return `${h}h ${m}m`;
  if (m > 0) return `${m}m ${s % 60}s`;
  return `${s}s`;
}

export function ago(ms) {
  return ms ? `${duration(Date.now() - ms)} ago` : '–';
}

// Node status as a word and as a `data-status` value for the status dot.
export function status(status) {
  switch (status?.state) {
    case 'online':
      return { text: status.phase === 'live' ? 'online' : status.phase, dot: 'online' };
    case 'stale':
      return { text: 'offline', dot: 'stale' };
    default:
      return { text: 'never connected', dot: 'unknown' };
  }
}

// Phase of a call (`CallPhase`) in words.
export function callPhase(p) {
  if (typeof p === 'string') {
    return { Tx: 'active', Hangtime: 'hangtime', Releasing: 'releasing' }[p] ?? p;
  }
  if (p?.Alerting) return p.Alerting.has_alerted ? 'ringing' : 'setting up';
  return '–';
}

export function yesNo(value) {
  return value ? 'yes' : 'no';
}

const TYPE_NAMES = { BaseStation: 'Base station', SubscriberService: 'Subscriber service', NetworkCore: 'Network core' };

export function nodeTypeName(nodeType) {
  return TYPE_NAMES[nodeType] ?? nodeType ?? 'Unknown type';
}

// Registered MSes of a base station as a number, or null when not known or not current.
export function liveMsCount(summary) {
  return summary.ms_count?.freshness === 'live' ? summary.ms_count.data : null;
}
