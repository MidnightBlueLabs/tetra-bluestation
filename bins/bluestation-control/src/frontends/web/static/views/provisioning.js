// `#/provisioning`: the subscriber provisioning held by the subscriber service and mirrored by
// this service. Above the tabs, the provisioning status: the subscriber services offering it and
// how far each base station applied it. The tabs (kept in the URL, `#/provisioning?tab=radios`)
// show the talkgroup profiles, the MS profiles and MSes, and, once air interface encryption is
// approved, the enabled algorithms and CCKs. Every change is a dashboard action, checked by the
// server and sent to the one subscriber service the provisioning is managed at. Keys can be set
// here but are never shown.
import { api } from '../api.js';
import { h, placeholder } from '../components/dom.js';
import { dateTime, status } from '../components/format.js';
import { card, count } from '../components/freshness.js';
import { keyBadge, roleBadge, syncBadge, versionText, versionTitle } from '../components/provisioning.js';
import { table } from '../components/table.js';
import { nodeHref } from '../router.js';
import { store } from '../store.js';

const MAX_SSI = 0xFFFFFF;
const ALGS = [['', 'Clear'], ['tea1', 'TEA1'], ['tea2', 'TEA2'], ['tea3', 'TEA3']];
const KEY_DIGITS = 32;

function algValue(encryption) {
  return encryption ? encryption.alg.toLowerCase() : '';
}

function encryptionText(encryption) {
  return encryption ? encryption.alg.toUpperCase() : 'clear';
}

// Algorithm of an MS, as in ALGS: '' for a clear-only MS.
function msAlgValue(ms) {
  return ms?.aie_alg ? ms.aie_alg.toLowerCase() : '';
}

function algText(value) {
  return value ? value.toUpperCase() : 'clear';
}

function algsText(algs) {
  return algs.length ? algs.map(algText).join(', ') : 'none';
}

// Algorithms ('' for clear) of the groups MS profile `profile` can use: those of the enabled
// talkgroup profiles in its groups, and the default talkgroup profile's if its groups hold a
// GSSI without a profile of its own. Sorted, clear first.
function profileAlgs(p, profile) {
  const inGroups = (gssi) => profile.groups.some(([start, end]) => gssi >= start && gssi <= end);
  const own = p.tg_profiles.filter((t) => inGroups(t.gssi));
  const algs = new Set(own.filter((t) => t.enabled).map((t) => algValue(t.encryption)));
  const size = profile.groups.reduce((n, [start, end]) => n + end - start + 1, 0);
  if (p.default_tg_profile && size > own.length) algs.add(algValue(p.default_tg_profile.encryption));
  return [...algs].sort();
}

// The algorithms of `algs` that an MS with algorithm `msAlg` can't use: it only uses clear
// groups and groups of its own algorithm.
function unsupportedAlgs(algs, msAlg) {
  return algs.filter((alg) => alg !== '' && alg !== msAlg);
}

function groupsText(ranges) {
  if (ranges.length === 1 && ranges[0][0] === 0 && ranges[0][1] === MAX_SSI) return 'all';
  if (ranges.length === 0) return 'none';
  return ranges.map(([s, e]) => (s === e ? String(s) : `${s}-${e}`)).join(', ');
}

// "all", or GSSIs and ranges separated by commas or spaces: "100, 200-210".
function parseGroups(text) {
  const t = text.trim();
  if (t.toLowerCase() === 'all') return 'all';
  if (t === '') return [];
  return t.split(/[\s,]+/).map((token) => {
    const m = /^(\d+)(?:-(\d+))?$/.exec(token);
    if (!m) throw new Error(`'${token}' is not a GSSI or a range like 200-210`);
    return m[2] === undefined ? Number(m[1]) : [Number(m[1]), Number(m[2])];
  });
}

function parseSsi(text, what) {
  const t = text.trim();
  if (!/^\d+$/.test(t) || Number(t) > MAX_SSI) throw new Error(`${what} must be a number from 0 to ${MAX_SSI}`);
  return Number(t);
}

function responseError(result) {
  const error = result.response?.Error?.error;
  if (typeof error === 'string') return error;
  if (error && typeof error === 'object') {
    const [kind, detail] = Object.entries(error)[0];
    return detail ? `${kind}: ${detail}` : kind;
  }
  return `the subscriber service answered: ${result.status}`;
}

// Send an action; throws with a readable message unless it succeeded.
async function run(action) {
  const result = await api.provisioningAction(action);
  store.refreshProvisioning();
  if (result.status !== 'ok') throw new Error(responseError(result));
  return result;
}

function textInput(value, attrs = {}) {
  return h('input', { type: 'text', autocomplete: 'off', spellcheck: 'false', value: value ?? '', ...attrs });
}

// Algorithms the subscriber service lets talkgroups require, e.g. ['tea1', 'tea3']; none:
// encryption is disabled.
function enabledAlgs(p) {
  return (p.aie_algs ?? []).map((alg) => alg.toLowerCase());
}

function algSelect(current, enabled) {
  const options = ALGS.filter(([value]) => value === '' || enabled.includes(value));
  return h('select', {}, options.map(([value, text]) => h('option', { value, selected: value === current ? 'selected' : null }, text)));
}

// The encryption fields of a talkgroup editor: the algorithm and end-to-end encryption, or a
// fixed "clear" for both while encryption is disabled. `read()` gives the values to send.
function encryptionFields(p, current) {
  const enabled = enabledAlgs(p);
  if (enabled.length === 0) {
    const clear = () => h('div', { class: 'field-fixed' }, 'clear');
    return {
      fields: [
        field('AIE', clear(), 'Encryption is disabled at the subscriber service (no algorithm enabled)'),
        field('End-to-end encryption', clear()),
      ],
      read: () => ({ alg: null, etee: false }),
    };
  }
  const alg = algSelect(algValue(current?.encryption), enabled);
  const etee = eteeCheckbox(current?.etee);
  return {
    fields: [field('AIE', alg, 'Required air interface encryption of the group\u2019s calls'), eteeField(etee)],
    read: () => ({ alg: alg.value || null, etee: etee.checked }),
  };
}

// The AIE field of an MS editor: the algorithm the radio supports, or a fixed "clear" while
// encryption is disabled. `read()` gives the value, '' for clear.
function msAlgField(p, ms) {
  const enabled = enabledAlgs(p);
  if (enabled.length === 0) {
    return {
      field: field('AIE', h('div', { class: 'field-fixed' }, 'clear'), 'Encryption is disabled at the subscriber service (no algorithm enabled)'),
      input: null,
      read: () => '',
    };
  }
  const input = algSelect(msAlgValue(ms), enabled);
  return {
    field: field('AIE', input, 'Air interface encryption algorithm the radio supports'),
    input,
    read: () => input.value,
  };
}

function eteeCheckbox(checked) {
  return h('input', { type: 'checkbox', checked: checked ? 'checked' : null });
}

function eteeField(input) {
  return h('label', { class: 'check' }, input,
    h('span', {}, 'Calls must use end-to-end encryption'));
}

function eteeText(etee) {
  return etee ? 'required' : 'clear';
}

function enabledText(enabled) {
  return enabled ? 'yes' : 'disabled';
}

// Disabled talkgroup profiles and MSes are drawn subdued.
function disabledRow(entry) {
  return entry.enabled ? null : 'row--disabled';
}

// How far `text` is from an auth key K: 128 bits, as 32 hexadecimal digits.
function keyCheck(text) {
  const k = text.trim();
  if (k === '') return { state: 'empty', text: '' };
  if (/[^0-9a-fA-F]/.test(k)) return { state: 'invalid', text: 'Not hexadecimal: use only the digits 0-9 and a-f' };
  if (k.length !== KEY_DIGITS) {
    return { state: 'invalid', text: `${k.length} hexadecimal digit${k.length === 1 ? '' : 's'}; a 128-bit key has ${KEY_DIGITS}` };
  }
  return { state: 'ok', text: `128-bit key: ${KEY_DIGITS} hexadecimal digits` };
}

// An auth key as 32 hexadecimal digits, or null if left empty.
function parseKey(text) {
  const check = keyCheck(text);
  if (check.state === 'empty') return null;
  if (check.state === 'invalid') throw new Error(`The auth key must be 128 bits (${KEY_DIGITS} hexadecimal digits). ${check.text}.`);
  return text.trim();
}

// A password field, so a key is not shown on screen; it is dropped with its form. Checks the
// key while it is typed; there is no length limit, so a pasted key is never silently cut.
function keyField(hint) {
  const input = h('input', { type: 'password', autocomplete: 'off', spellcheck: 'false', class: 'mono' });
  const check = h('small', { class: 'field-hint key-check', 'aria-live': 'polite' });
  input.addEventListener('input', () => {
    const { state, text } = keyCheck(input.value);
    check.textContent = text;
    check.dataset.state = state;
    input.setAttribute('aria-invalid', String(state === 'invalid'));
  });
  return { input, field: h('label', { class: 'field' }, h('span', {}, 'Auth key'), input, check, h('small', { class: 'field-hint' }, hint)) };
}

function field(label, input, hint) {
  return h('label', { class: 'field' }, h('span', {}, label), input, hint ? h('small', { class: 'field-hint' }, hint) : null);
}

export function render(container) {
  const unwatch = store.watchProvisioning();
  // At most one editor is open; it keeps its element across redraws, so typing survives them.
  let editor = null; // { section, form }
  let shown = null;
  const notice = h('p', { class: 'notice', role: 'status', hidden: true });

  function say(text, tone = 'ok') {
    notice.textContent = text;
    notice.dataset.tone = tone;
    notice.hidden = !text;
  }

  function close() {
    editor = null;
    draw(true);
  }

  function open(section, title, fields, submit) {
    const error = h('p', { class: 'form-error', role: 'alert' });
    const save = h('button', { type: 'submit', class: 'button button--primary' }, 'Save');
    const form = h('form', { class: 'editor', novalidate: true },
      h('h3', { class: 'subhead' }, title),
      h('div', { class: 'editor-fields' }, fields),
      h('div', { class: 'editor-actions' }, save, h('button', { type: 'button', class: 'button', onclick: close }, 'Cancel')),
      error);
    form.addEventListener('submit', async (event) => {
      event.preventDefault();
      error.textContent = '';
      save.disabled = true;
      try {
        const done = await submit();
        say(done);
        close();
      } catch (err) {
        error.textContent = err.message;
      } finally {
        save.disabled = false;
      }
    });
    editor = { section, form };
    say('');
    draw(true);
    form.querySelector('input:not([readonly]), select')?.focus();
  }

  // An action from a row or card button, after confirming it if `question` is set.
  async function act(action, done, question) {
    if (question && !window.confirm(question)) return;
    say('');
    try {
      await run(action);
      say(done);
    } catch (err) {
      say(err.message, 'error');
    }
  }

  function editorFor(section) {
    return editor?.section === section ? editor.form : null;
  }

  function button(text, onclick, { disabled, primary } = {}) {
    return h('button', {
      type: 'button',
      class: primary ? 'button button--primary button--sm' : 'button button--sm',
      disabled: disabled ? 'disabled' : null,
      title: disabled || null,
      onclick,
    }, text);
  }

  // --- Talkgroup profiles -------------------------------------------------------------------

  function editTg(profile, p) {
    const gssi = textInput(profile?.gssi, { inputmode: 'numeric', readonly: profile ? 'readonly' : null });
    const label = textInput(profile?.label, { maxlength: 64 });
    const encryption = encryptionFields(p, profile);
    const enabled = h('input', { type: 'checkbox', checked: profile?.enabled === false ? null : 'checked' });
    open('tg', profile ? `Talkgroup ${profile.gssi}` : 'New talkgroup profile',
      [field('GSSI', gssi), field('Label', label), ...encryption.fields,
        h('label', { class: 'check' }, enabled, h('span', {}, 'Enabled: the group may be used. A disabled group can\u2019t, even with a default talkgroup profile'))],
      async () => {
        const g = parseSsi(gssi.value, 'The GSSI');
        await run({ action: 'put_tg_profile', gssi: g, label: label.value, ...encryption.read(), enabled: enabled.checked });
        return `Talkgroup profile ${g} saved.`;
      });
  }

  function tgCard(p, locked) {
    const rows = table([
      { title: 'GSSI', value: (t) => String(t.gssi), className: 'mono' },
      { title: 'Label', value: (t) => t.label },
      { title: 'AIE', value: (t) => encryptionText(t.encryption) },
      { title: 'E2EE', value: (t) => eteeText(t.etee) },
      { title: 'Enabled', value: (t) => enabledText(t.enabled) },
      {
        title: '',
        className: 'row-actions',
        value: (t) => [
          button('Edit', () => editTg(t, p), { disabled: locked }),
          button('Delete', () => act({ action: 'delete_tg_profile', gssi: t.gssi }, `Talkgroup profile ${t.gssi} deleted.`,
            `Delete the talkgroup profile of GSSI ${t.gssi}?`), { disabled: locked }),
        ],
      },
    ], p.tg_profiles, 'No talkgroup profiles.', { rowClass: disabledRow });
    return card(['Talkgroup profiles', count(p.tg_profiles.length)], {
      hint: 'A GSSI without a profile uses the default profile, if one is set',
      footer: editorFor('tg') ?? button('Add talkgroup profile', () => editTg(null, p), { disabled: locked, primary: true }),
    }, rows);
  }

  function editDefaultTg(current, p) {
    const label = textInput(current?.label ?? 'Default', { maxlength: 64 });
    const encryption = encryptionFields(p, current);
    open('default', 'Default talkgroup profile', [field('Label', label), ...encryption.fields], async () => {
      await run({ action: 'set_default_tg_profile', label: label.value, ...encryption.read() });
      return 'Default talkgroup profile saved.';
    });
  }

  function defaultTgCard(p, locked) {
    const d = p.default_tg_profile;
    const body = d
      ? h('dl', { class: 'facts facts--inline' },
        h('div', {}, h('dt', {}, 'Label'), h('dd', {}, d.label)),
        h('div', {}, h('dt', {}, 'AIE'), h('dd', {}, encryptionText(d.encryption))),
        h('div', {}, h('dt', {}, 'E2EE'), h('dd', {}, eteeText(d.etee))))
      : h('p', { class: 'empty' }, 'None: a GSSI without explicitly defined talkgroup profile can\u2019t be used.');
    const actions = editorFor('default') ?? [
      button(d ? 'Edit' : 'Set default profile', () => editDefaultTg(d, p), { disabled: locked, primary: !d }),
      d ? button('Clear', () => act({ action: 'clear_default_tg_profile' }, 'Default talkgroup profile cleared.',
        'Clear the default talkgroup profile? GSSIs without associated profile will become unusable'), { disabled: locked }) : null,
    ];
    return card('Default talkgroup profile', { hint: 'Used for calls on undefined GSSIs (without associated profile)', footer: actions }, body);
  }

  // --- MS profiles --------------------------------------------------------------------------

  function editMsProfile(profile) {
    const label = textInput(profile?.label, { maxlength: 64 });
    const groups = textInput(profile ? groupsText(profile.groups) : 'all');
    open('ms-profile', profile ? `MS profile ${profile.id}` : 'New MS profile',
      [field('Label', label), field('Groups', groups, '"all", or GSSIs and ranges: 100, 200-210')],
      async () => {
        const parsed = parseGroups(groups.value);
        await run({ action: 'put_ms_profile', id: profile?.id ?? null, label: label.value, groups: parsed });
        return profile ? `MS profile ${profile.id} saved.` : 'MS profile created.';
      });
  }

  function unknownMsSelector(p, locked) {
    const select = h('select', {
      disabled: locked ? 'disabled' : null,
      'aria-label': 'MS profile of unknown ISSIs',
      onchange: (e) => {
        const value = e.target.value;
        const action = value === '' ? { action: 'clear_unknown_ms_profile' } : { action: 'set_unknown_ms_profile', id: Number(value) };
        const question = value === ''
          ? 'Refuse every ISSI without an MS record?'
          : 'Let every ISSI without an MS record register with this MS profile?';
        act(action, 'Unknown-MS profile saved.', question).finally(() => draw(true));
      },
    },
    h('option', { value: '', selected: p.unknown_ms_profile === null ? 'selected' : null }, 'Refused'),
    p.ms_profiles.map((m) => h('option', { value: String(m.id), selected: m.id === p.unknown_ms_profile ? 'selected' : null }, `${m.label} (${m.id})`)));
    return h('label', { class: 'inline-field' }, h('span', {}, 'Unknown ISSIs'), select);
  }

  function msProfilesCard(p, locked) {
    const usedBy = (id) => {
      const n = p.mses.filter((m) => m.profiles.includes(id)).length;
      const parts = n ? [`${n} ${n === 1 ? 'MS' : 'MSes'}`] : [];
      if (p.unknown_ms_profile === id) parts.push('unknown ISSIs');
      return parts.length ? parts.join(', ') : '–';
    };
    const rows = table([
      { title: 'ID', value: (m) => String(m.id), className: 'mono' },
      { title: 'Label', value: (m) => m.label },
      { title: 'Groups', value: (m) => h('span', { class: 'mono' }, groupsText(m.groups)) },
      { title: 'AIE', value: (m) => algsText(profileAlgs(p, m)) },
      { title: 'Used by', value: (m) => usedBy(m.id) },
      {
        title: '',
        className: 'row-actions',
        value: (m) => [
          button('Edit', () => editMsProfile(m), { disabled: locked }),
          button('Delete', () => act({ action: 'delete_ms_profile', id: m.id }, `MS profile ${m.id} deleted.`,
            `Delete MS profile ${m.label} (${m.id})?`), { disabled: locked }),
        ],
      },
    ], p.ms_profiles, 'No MS profiles.');
    return card(['MS profiles', count(p.ms_profiles.length)], {
      hint: 'Profiles to assign to MSes. Assign a default profile to allow unknown ISSIs onto the network as well',
      footer: editorFor('ms-profile') ?? button('Add MS profile', () => editMsProfile(null), { disabled: locked, primary: true }),
    }, unknownMsSelector(p, locked), rows);
  }

  // --- MSes ---------------------------------------------------------------------------------

  function editMs(ms, p) {
    const issi = textInput(ms?.issi, { inputmode: 'numeric', readonly: ms ? 'readonly' : null });
    const label = textInput(ms?.label, { maxlength: 64 });
    const tei = textInput(ms?.tei, { inputmode: 'numeric' });
    const enabled = h('input', { type: 'checkbox', checked: ms ? (ms.enabled ? 'checked' : null) : 'checked' });
    const aie = msAlgField(p, ms);
    const profiles = p.ms_profiles.map((m) => {
      const algs = profileAlgs(p, m);
      const input = h('input', { type: 'checkbox', checked: ms?.profiles.includes(m.id) ? 'checked' : null });
      const label = `${m.label} (${m.id})`;
      const choice = h('label', { class: 'check' }, input, h('span', {}, label, h('small', { class: 'choice-note' }, algsText(algs))));
      return { id: m.id, input, label, algs, choice };
    });
    // An MS only uses clear groups and groups of its own algorithm.
    const markIncompatible = () => {
      const msAlg = aie.read();
      for (const c of profiles) {
        const missing = unsupportedAlgs(c.algs, msAlg);
        c.choice.dataset.incompatible = String(missing.length > 0);
        c.choice.title = missing.length ? `Uses ${algsText(missing)}, which a ${algText(msAlg)} MS doesn\u2019t support` : '';
      }
    };
    aie.input?.addEventListener('change', markIncompatible);
    markIncompatible();
    // A new MS can get its key straight away; an existing one through "Edit auth key".
    const key = ms ? null : keyField('Optional; must match the radio. It can\u2019t be read back.');
    open('ms', ms ? `MS ${ms.issi}` : 'New MS', [
      field('ISSI', issi),
      field('Label', label, 'Optional'),
      field('TEI', tei, 'Optional; decimal or 0x hexadecimal'),
      aie.field,
      key?.field,
      h('label', { class: 'check' }, enabled, h('span', {}, 'Enabled: may use the network')),
      h('fieldset', { class: 'editor-choices' }, h('legend', {}, 'MS profiles (at least one), with the AIE of their groups'),
        profiles.length ? profiles.map((c) => c.choice) : h('p', { class: 'empty' }, 'Add an MS profile first.')),
    ], async () => {
      const i = parseSsi(issi.value, 'The ISSI');
      const chosen = profiles.filter((c) => c.input.checked);
      if (chosen.length === 0) throw new Error('Choose at least one MS profile.');
      const msAlg = aie.read();
      const incompatible = chosen.filter((c) => unsupportedAlgs(c.algs, msAlg).length > 0);
      if (incompatible.length) {
        const which = incompatible.map((c) => `${c.label} (uses ${algsText(unsupportedAlgs(c.algs, msAlg))})`).join(', ');
        throw new Error(`A ${algText(msAlg)} MS can only use clear groups${msAlg ? ` and ${algText(msAlg)} groups` : ''}: ${which}.`);
      }
      const k = key ? parseKey(key.input.value) : null;
      await run({
        action: 'put_ms',
        issi: i,
        label: label.value || null,
        tei: tei.value || null,
        enabled: enabled.checked,
        profiles: chosen.map((c) => c.id),
        alg: msAlg || null,
        key: k,
      });
      return `MS ${i} saved.`;
    });
  }

  // Set, replace or (left empty) remove the authentication key of an MS.
  function editKey(ms) {
    const key = keyField(ms.has_key
      ? 'Replaces the key, or empty to remove it. The current key can\u2019t be read back.'
      : 'Must match the radio. It can\u2019t be read back. Empty: no key.');
    open('ms', `Auth key of MS ${ms.issi}`, [key.field], async () => {
      const k = parseKey(key.input.value);
      if (k) {
        await run({ action: 'set_ms_key', issi: ms.issi, key: k });
        return `Auth key of MS ${ms.issi} set.`;
      }
      if (!ms.has_key) return `MS ${ms.issi} has no auth key.`;
      if (!window.confirm(`Remove the auth key of MS ${ms.issi}? It is then allowed to register without authentication.`)) {
        throw new Error('The auth key was kept.');
      }
      await run({ action: 'wipe_ms_key', issi: ms.issi });
      return `Auth key of MS ${ms.issi} removed.`;
    });
  }

  function msesCard(p, locked) {
    const profileLabels = new Map(p.ms_profiles.map((m) => [m.id, m.label]));
    const rows = table([
      { title: 'ISSI', value: (m) => String(m.issi), className: 'mono' },
      { title: 'Label', value: (m) => m.label ?? '–' },
      { title: 'TEI', value: (m) => m.tei ?? '–', className: 'mono' },
      { title: 'Enabled', value: (m) => enabledText(m.enabled) },
      { title: 'AIE', value: (m) => algText(msAlgValue(m)) },
      { title: 'Auth key', value: (m) => keyBadge(m.has_key) },
      { title: 'MS profiles', value: (m) => m.profiles.map((id) => profileLabels.get(id) ?? String(id)).join(', ') },
      {
        title: '',
        className: 'row-actions',
        value: (m) => [
          button('Edit', () => editMs(m, p), { disabled: locked }),
          button('Edit auth key', () => editKey(m), { disabled: locked }),
          button('Delete', () => act({ action: 'delete_ms', issi: m.issi }, `MS ${m.issi} deleted.`,
            `Delete MS ${m.issi} and its auth key?`), { disabled: locked }),
        ],
      },
    ], p.mses, 'No MSes.', { rowClass: disabledRow });
    return card(['MSes', count(p.mses.length)], {
      hint: 'A listed, enabled MS is allowed onto the network using these settings',
      footer: editorFor('ms') ?? button('Add MS', () => editMs(null, p), { disabled: locked || (p.ms_profiles.length === 0 && 'Add an MS profile first'), primary: true }),
    }, rows);
  }

  // --- Security -----------------------------------------------------------------------------

  function ccksCard(p) {
    const ccks = p.ccks ?? [];
    const newest = ccks.length ? ccks[ccks.length - 1].cck_id : null;
    const body = p.ccks === null
      ? h('p', { class: 'empty' }, 'Not listed: the subscriber service must grant SubscriberProvisioningManage.')
      : table([
        { title: 'CCK ID', value: (c) => [String(c.cck_id), c.cck_id === newest ? h('span', { class: 'pill' }, 'newest') : null], className: 'mono' },
        { title: 'Generated', value: (c) => dateTime(c.created_unix_ms) },
        { title: 'Key', value: () => 'hidden' },
      ], [...ccks].reverse(), 'No CCKs.');
    const cannot = !p.can_generate_cck && (p.edit_error ?? 'The subscriber service does not allow generating CCKs');
    return card(['Common cipher keys', count(ccks.length)], {
      hint: 'Base stations use the newest CCK from their next start on; stored at SubscriberService',
      footer: button('Generate new CCK', () => act({ action: 'generate_cck' }, 'New CCK generated.',
        'Generate a new CCK? Base stations use it once they restart.'), { disabled: cannot, primary: true }),
    }, body);
  }

  // Algorithms the subscriber service enables, the talkgroup profiles requiring each and the
  // MSes supporting each.
  function cryptoCard(p) {
    const enabled = enabledAlgs(p);
    const usedBy = (alg) => {
      const n = p.tg_profiles.filter((t) => algValue(t.encryption) === alg).length;
      const parts = n ? [`${n} talkgroup profile${n === 1 ? '' : 's'}`] : [];
      if (p.default_tg_profile && algValue(p.default_tg_profile.encryption) === alg) parts.push('default profile');
      return parts.length ? parts.join(', ') : '–';
    };
    const rows = ALGS.filter(([value]) => value !== '').map(([value, text]) => ({ value, text, enabled: enabled.includes(value) }));
    const radios = (alg) => {
      const n = p.mses.filter((m) => msAlgValue(m) === alg).length;
      return n ? `${n} ${n === 1 ? 'MS' : 'MSes'}` : '–';
    };
    return card('Air interface encryption', { hint: 'Algorithms talkgroups and MSes may use, as approved for the subscriber service (approve-aie)' },
      table([
        { title: 'Algorithm', value: (a) => a.text, className: 'mono' },
        { title: 'Status', value: (a) => (a.enabled ? h('span', { class: 'pill pill--on' }, 'enabled') : 'not approved') },
        { title: 'Required by', value: (a) => usedBy(a.value) },
        { title: 'Supported by', value: (a) => radios(a.value) },
      ], rows, 'No algorithms.', { rowClass: disabledRow }));
  }

  // --- Provisioning status ------------------------------------------------------------------

  function statusCard(p) {
    const isService = (n) => n.type === 'subscriber_service';
    const version = (n) => (isService(n) ? n.version : n.sync.applied);
    return card(['Provisioning status', count(p.nodes.length)], {
      hint: 'The subscriber services offering the provisioning, and the version each base station applied',
    }, table([
      { title: 'Node', value: (n) => h('a', { href: nodeHref(n.key), class: 'status', dataset: { status: status(n.status).dot } }, n.label) },
      { title: 'Type', value: (n) => (isService(n) ? 'Subscriber service' : 'Base station') },
      { title: 'Provisioning', value: (n) => (isService(n) ? roleBadge(n.role) : syncBadge(n.sync)) },
      { title: 'Version', value: (n) => h('span', { title: versionTitle(version(n)) }, versionText(version(n))) },
    ], p.nodes, 'No subscriber services or base stations declared.'));
  }

  // --- Tabs ---------------------------------------------------------------------------------

  const TABS = [
    { id: 'talkgroups', title: 'Talkgroups', count: (p) => p.tg_profiles.length, cards: (p, locked) => [defaultTgCard(p, locked), tgCard(p, locked)] },
    { id: 'radios', title: 'Radios', count: (p) => p.mses.length, cards: (p, locked) => [msProfilesCard(p, locked), msesCard(p, locked)] },
    // Only once air interface encryption is approved for the subscriber service
    { id: 'security', title: 'Security', visible: (p) => enabledAlgs(p).length > 0, cards: (p) => [cryptoCard(p), ccksCard(p)] },
  ];
  let selected = new URLSearchParams(window.location.hash.split('?')[1] ?? '').get('tab');

  // Switch tabs without a navigation, which would rebuild the page and drop an open editor.
  function select(id) {
    selected = id;
    window.history.replaceState(null, '', id === TABS[0].id ? '#/provisioning' : `#/provisioning?tab=${id}`);
    draw(true);
    container.querySelector(`[role="tab"][data-tab="${id}"]`)?.focus();
  }

  function tabbed(p, locked) {
    const tabs = TABS.filter((t) => !t.visible || t.visible(p));
    const current = tabs.find((t) => t.id === selected) ?? tabs[0];
    const onkeydown = (event) => {
      const step = { ArrowRight: 1, ArrowLeft: -1 }[event.key];
      const i = tabs.indexOf(current);
      const next = event.key === 'Home' ? 0 : event.key === 'End' ? tabs.length - 1 : step ? (i + step + tabs.length) % tabs.length : null;
      if (next === null) return;
      event.preventDefault();
      select(tabs[next].id);
    };
    const list = h('div', { class: 'tabs', role: 'tablist', 'aria-label': 'Subscriber provisioning' }, tabs.map((t) => h('button', {
      type: 'button',
      role: 'tab',
      id: `provisioning-tab-${t.id}`,
      class: t === current ? 'tab active' : 'tab',
      dataset: { tab: t.id },
      'aria-selected': String(t === current),
      'aria-controls': 'provisioning-panel',
      tabindex: t === current ? '0' : '-1',
      onclick: () => select(t.id),
      onkeydown,
    }, t.title, t.count ? count(t.count(p)) : null)));
    const panel = h('div', { class: 'tab-panel', role: 'tabpanel', id: 'provisioning-panel', 'aria-labelledby': `provisioning-tab-${current.id}` },
      current.cards(p, locked));
    return [list, panel];
  }

  function draw(force = false) {
    const p = store.get().provisioning;
    const current = JSON.stringify(p);
    if (!force && current === shown) return;
    shown = current;
    const sourceText = p?.source
      ? ['Managed at ', h('a', { href: nodeHref(p.source) }, p.source), p.version ? h('span', { title: versionTitle(p.version) }, `, ${versionText(p.version)}`) : null]
      : 'Talkgroups, MS profiles, MSes and CCKs held by the subscriber service.';
    const head = h('div', { class: 'page-head' },
      h('div', {}, h('h1', {}, 'Subscribers and groups'), h('p', { class: 'page-subtitle' }, sourceText)));
    if (!p) {
      container.replaceChildren(head, placeholder('Loading…'));
      return;
    }
    // Moving the open editor back into the page would drop the focus and caret; restore them.
    const active = editor?.form.contains(document.activeElement) ? document.activeElement : null;
    const caret = active && 'selectionStart' in active ? [active.selectionStart, active.selectionEnd] : null;
    const locked = p.edit_error ?? false;
    const warning = p.error
      ? h('p', { class: 'notice', dataset: { tone: 'warn' } }, p.error)
      : p.edit_error && h('p', { class: 'notice', dataset: { tone: 'warn' } }, `Read only: ${p.edit_error}`);
    const sections = p.error ? [] : tabbed(p, locked);
    container.replaceChildren(...[head, notice, warning, statusCard(p), ...sections].filter(Boolean));
    if (active) {
      active.focus();
      if (caret) {
        try {
          active.setSelectionRange(...caret);
        } catch {
          // Not every input type has a caret.
        }
      }
    }
  }

  const unsubscribe = store.subscribe(() => draw());
  draw();
  return () => {
    unsubscribe();
    unwatch();
  };
}
