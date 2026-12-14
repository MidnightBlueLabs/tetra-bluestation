// One-line descriptions of stored history rows, from their category, kind and JSON payload.
// Payload shapes: lifecycle, alert and auth events as {kind, data}; telemetry as the
// externally tagged TelemetryEvent ({"MsRegistration": {...}}); snapshots as {aspect, data};
// commands as the command record. Anything unknown falls back to compact JSON.

const MAX_FALLBACK = 140;

function list(values) {
  return Array.isArray(values) && values.length ? values.join(', ') : '–';
}

function plural(n, word, many = `${word}s`) {
  return `${n} ${n === 1 ? word : many}`;
}

function fallback(payload) {
  if (payload === null || payload === undefined) return '';
  const text = typeof payload === 'string' ? payload : JSON.stringify(payload);
  return text.length > MAX_FALLBACK ? `${text.slice(0, MAX_FALLBACK)}…` : text;
}

function lifecycle(kind, data) {
  switch (kind) {
    case 'connected': return `Connected from ${data?.peer ?? '?'}`;
    case 'identified': return 'Capabilities received';
    case 'live': return 'Subscriptions and snapshots complete';
    case 'disconnected': return `Disconnected: ${data?.reason ?? '?'}`;
    case 'restarted': return `Restarted (boot ${data?.previous_boot_id} → ${data?.boot_id})`;
    default: return null;
  }
}

function call(c) {
  if (!c) return 'call';
  const parties = [c.caller === 0 ? 'network' : c.caller, c.callee].filter((p) => p !== undefined).join(' → ');
  return `Call ${c.call_id}${c.kind ? ` (${String(c.kind).toLowerCase()})` : ''}${parties ? `: ${parties}` : ''}`;
}

// One change to the subscriber provisioning (`SubscriberProvisioningChange`).
function provisioningChange(change) {
  const [variant, d] = Object.entries(change ?? {})[0] ?? [];
  switch (variant) {
    case 'PutTgProfile': return `talkgroup profile ${d?.gssi} set`;
    case 'DeleteTgProfile': return `talkgroup profile ${d?.gssi} deleted`;
    case 'PutMsProfile': return `MS profile ${d?.id} set`;
    case 'DeleteMsProfile': return `MS profile ${d?.id} deleted`;
    case 'PutMs': return `MS ${d?.issi} set`;
    case 'DeleteMs': return `MS ${d?.issi} deleted`;
    case 'SetUnknownMsProfile': return d?.id === null || d?.id === undefined ? 'unknown ISSIs refused' : `unknown ISSIs get MS profile ${d.id}`;
    case 'SetDefaultTgProfile': return d?.profile ? 'default talkgroup profile set' : 'default talkgroup profile cleared';
    default: return fallback(change);
  }
}

function telemetry(payload) {
  const [variant, d] = Object.entries(payload ?? {})[0] ?? [];
  switch (variant) {
    case 'MsRegistration': return `ISSI ${d?.ms?.issi ?? '?'} registered${d?.ms?.attached_groups?.length ? `, groups ${list(d.ms.attached_groups)}` : ''}`;
    case 'MsDeregistration': return `ISSI ${d?.issi} deregistered`;
    case 'MsGroupAttach': return `ISSI ${d?.issi} attached to ${list(d?.gssis)}`;
    case 'MsGroupDetach': return `ISSI ${d?.issi} detached from ${list(d?.gssis)}`;
    case 'CallStarted': return `${call(d?.call)} started`;
    case 'CallUpdated': return `${call(d?.call)} updated`;
    case 'CallEnded': return `Call ${d?.call_id} ended after ${Math.round((d?.duration_ms ?? 0) / 1000)} s`;
    case 'EndpointStateChanged': {
      const e = d?.endpoint ?? {};
      return `${e.kind} ${e.address}: ${String(e.state ?? '?').toLowerCase()}`;
    }
    case 'InboundSessionChanged': {
      const s = d?.session ?? {};
      return `${s.kind} peer ${s.username ?? 'unauthenticated'} (${s.peer}) ${d?.connected ? 'connected' : 'disconnected'}`;
    }
    case 'Custom': return `Custom ${d?.kind ?? '?'}: ${fallback(d?.raw_data ?? '')}`;
    case 'SubscriberProvisioning': return `Subscriber provisioning revision ${d?.version?.revision ?? '?'}: ${d?.change ? provisioningChange(d.change) : 'current version'}`;
    default: return null;
  }
}

function snapshot(payload) {
  const data = payload?.data;
  switch (payload?.aspect) {
    case 'capabilities': return 'Capabilities';
    case 'mses': return `${plural(data?.length ?? 0, 'registered MS', 'registered MSes')}`;
    case 'calls': return `${plural(data?.length ?? 0, 'ongoing call')}`;
    case 'connectivity': {
      const outbound = (data?.netcom?.length ?? 0) + (data?.brew ? 1 : 0);
      return `${plural(outbound, 'endpoint')}, ${plural(data?.inbound?.length ?? 0, 'inbound peer')}`;
    }
    default: return null;
  }
}

function command(kind, c) {
  // Actions are stored as {"type": "<action>", ...parameters}.
  const action = c?.action && typeof c.action === 'object'
    ? [kindLabel(String(c.action.type ?? 'action')), ...Object.entries(c.action).filter(([k]) => k !== 'type').map(([k, v]) => `${k}=${JSON.stringify(v)}`)].join(' ')
    : c?.request_type;
  const who = c?.operator ? `${c.operator} (${c.origin})` : c?.origin;
  const parts = [`${action || 'Command'} by ${who ?? '?'}: ${kind}`];
  if (c?.error) parts.push(c.error);
  return parts.join(' — ');
}

export function summary(row) {
  const p = row.payload;
  let text = null;
  switch (row.category) {
    case 'lifecycle': text = lifecycle(row.kind, p?.data); break;
    case 'alert': text = row.kind === 'rejected' ? `Refused ${p?.data?.peer ?? '?'}: ${p?.data?.reason ?? '?'}` : p?.data?.message ?? null; break;
    case 'telemetry': text = telemetry(p); break;
    case 'snapshot': text = snapshot(p); break;
    case 'auth': text = `${p?.data?.username ?? 'unknown user'} from ${p?.data?.remote ?? '?'}`; break;
    case 'command': text = command(row.kind, p); break;
    default: break;
  }
  return text ?? fallback(p);
}

export function kindLabel(kind) {
  return kind.replaceAll('_', ' ');
}
