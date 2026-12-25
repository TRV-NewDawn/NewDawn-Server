// What is planned for later: the tasks, the form that plans one, and what came of each run.
import { can, duration, el, empty, field, form, link, load, notice, plural, quick, read, refresh, section, table, tag, toast, when, words } from './ui.js';
import { LINES, itemNode, nameItems, stacks } from './give.js';
import { PVP_MODES } from './worlds.js';

const HERE = Intl.DateTimeFormat().resolvedOptions().timeZone;
const ZONES = [...new Set(['UTC', ...(Intl.supportedValuesOf ? Intl.supportedValuesOf('timeZone') : [HERE])])];
const REPEATS = [['once', 'Once'], ['daily', 'Every day'], ['weekly', 'Every week']];
const WARNINGS = [60, 300, 900, 1800, 3600].map((seconds) => [String(seconds), `${duration(seconds)} before`]);
const SIGN_UP = [['open', 'Open to everyone'], ['invite', 'With an invite code'], ['off', 'Closed']];
const say = (choices, value) => (choices.find(([key]) => key === value) || [value, words(String(value))])[1];

// What a task can do: its method, its name, its fields from the params it has, how the params are made of them, and
// what it does in words.
const WORK = [
  {
    method: 'server.say', title: 'Say in chat',
    fields: (p) => [{ name: 'text', type: 'long', label: 'Line', max: 200, value: p.text }, { name: 'world', type: 'world', label: 'Where', optional: true, placeholder: 'Everywhere', value: p.world }],
    told: (p) => el('span', {}, 'Say ', el('q', {}, p.text), p.world ? [' in ', link(`#/worlds/${p.world}`, `world ${p.world}`)] : null),
  },
  {
    method: 'challenge.start', title: 'Start a challenge',
    fields: (p, rotation) => [{ name: 'key', type: 'select', label: 'Challenge', options: rotation.map((key) => [key, words(key)]), value: p.key }, { name: 'minutes', type: 'int', min: 1, max: 120, value: p.minutes || 20 }],
    told: (p) => `Start the challenge ${words(p.key)}`,
  },
  { method: 'challenge.stop', title: 'Stop the challenge', fields: () => [], told: () => 'Stop the challenge' },
  {
    method: 'pvp.open', title: 'Open a PvP match',
    fields: (p) => [
      { name: 'mode', type: 'select', label: 'Kind of match', options: PVP_MODES, value: p.mode },
      { name: 'kills', type: 'int', label: 'Kills to win', optional: true, min: 1, max: 500, placeholder: 'as usual', value: p.kills },
      { name: 'minutes', type: 'int', optional: true, min: 1, max: 60, placeholder: '5', value: p.minutes },
      { name: 'map', names: 'pvp_map', optional: true, max: 64, placeholder: 'The usual arena', value: p.map },
    ],
    told: (p) => `Open a PvP match: ${say(PVP_MODES, p.mode)}`,
  },
  {
    method: 'world.pvp', title: 'Turn PvP in a world on or off',
    fields: (p) => [{ name: 'world', type: 'world', value: p.world }, { name: 'enabled', type: 'select', label: 'PvP', options: [['on', 'On'], ['off', 'Off']], value: p.enabled === false ? 'off' : 'on' }],
    build: (v) => ({ ...v, enabled: v.enabled === 'on' }),
    told: (p) => el('span', {}, `Turn PvP ${p.enabled ? 'on' : 'off'} in `, link(`#/worlds/${p.world}`, `world ${p.world}`)),
  },
  {
    method: 'claims.grant_all', title: 'Give everyone a gift', stacks: true,
    fields: (p) => [{ name: 'text', type: 'select', label: 'The line on it', options: LINES, value: p.text || 'GiftFromOperationsTeam' }, { name: 'days', type: 'int', label: 'Days to claim it', min: 1, max: 365, value: p.days || 14 }],
    told: (p) => el('span', {}, 'Give everyone ', p.items.map(({ item, count }, i) => [i ? ', ' : null, `${count} `, itemNode(item)])),
  },
  {
    method: 'auth.signup', title: 'Open or close sign-ups',
    fields: (p) => [{ name: 'mode', type: 'select', label: 'Sign-ups', options: SIGN_UP, value: p.mode }],
    told: (p) => `Sign-ups: ${say(SIGN_UP, p.mode).toLowerCase()}`,
  },
  {
    method: 'server.shutdown', title: 'Restart the server',
    fields: (p) => [{ name: 'seconds', type: 'select', label: 'Warn players', options: WARNINGS, value: p.seconds || 300, help: 'Players read a countdown in chat. The server restarts when it ends.' }],
    build: (v) => ({ seconds: Number(v.seconds), restart: true }),
    told: (p) => `Restart the server, ${duration(p.seconds || 300)} after the first warning`,
  },
];
const workOf = (method) => WORK.find((work) => work.method === method);

// The part of the form that says what the task does.
function doing(task, rotation) {
  const mine = WORK.filter((work) => can(work.method) && (work.method !== 'challenge.start' || rotation.length));
  const holder = el('div', { class: 'form' });
  let now = null;
  const show = (method) => {
    const work = workOf(method);
    const params = (task && task.method === method && task.params) || {};
    const items = work.stacks ? stacks(params.items) : null;
    const fields = work.fields(params, rotation).map(field);
    holder.replaceChildren(...(items ? [items.node] : []), ...fields.map((f) => f.node));
    now = { work, items, fields };
  };
  const first = task && mine.some((work) => work.method === task.method) ? task.method : mine[0].method;
  const pick = field({ name: 'method', type: 'select', label: 'What it does', options: mine.map((work) => [work.method, work.title]), value: first, onchange: show });
  show(first);
  return { node: el('div', { class: 'form' }, pick.node, holder), read: () => {
    const values = now.items ? { items: now.items.read() } : {};
    let wrong = null;
    for (const f of now.fields) {
      f.say('');
      try {
        const value = f.read();
        if (value !== undefined) values[f.spec.name] = value;
        else if (!f.spec.optional) throw new Error('This is needed.');
      } catch (error) {
        f.say(error.message);
        wrong = wrong || f;
      }
    }
    if (wrong) { wrong.focus(); throw new Error('Something about what it does is not right yet.'); }
    const params = now.work.build ? now.work.build(values) : values;
    return Object.keys(params).length ? { method: now.work.method, params } : { method: now.work.method };
  } };
}

function planner(task, rotation) {
  if (!can('schedule.save') || !WORK.some((work) => can(work.method))) return null;
  const work = doing(task, rotation);
  const inner = form({
    title: task ? `Change ${task.name}` : 'Plan it', method: 'schedule.save', submit: task ? 'Save it' : 'Plan it', fixed: task ? { id: task.id } : {},
    fields: [
      { name: 'name', label: 'Name', max: 64, value: task ? task.name : undefined },
      { name: 'at', type: 'clock', label: task && task.repeat !== 'once' ? 'First time' : 'When', value: task ? task.at : undefined },
      { name: 'zone', label: 'Time zone', options: ZONES, value: task ? task.zone : HERE, help: 'The time is by the clock of this place, in summer and in winter.' },
      { name: 'repeat', type: 'select', label: 'How often', options: REPEATS, value: task ? task.repeat : 'once' },
    ],
    build: (values) => ({ ...values, ...work.read() }),
    confirm: (p) => (p.method === 'claims.grant_all' ? { title: 'Plan a gift for every player?', danger: false, button: 'Plan it', text: `It is given without asking again${p.repeat === 'once' ? '' : ', each time'}.` } : null),
    done: () => (task ? 'Saved. It runs with your rights from now.' : 'Planned.'),
    then: () => { if (task) { toast('Saved. It runs with your rights from now.'); location.hash = '#/server/schedule'; } else refresh(); },
  });
  inner.querySelector('.form-end').before(work.node);
  return inner;
}

const next = (task) => (task.next
  ? el('span', { title: `${new Date(task.next).toLocaleString('en-GB')} on this device` }, `${task.next_there.slice(0, 16)}, ${task.zone} (UTC${task.next_there.slice(17)})`)
  : task.paused ? tag('paused') : tag('over'));
const told = (task) => { const work = workOf(task.method); return work ? work.told(task.params || {}) : task.method; };

const OUTCOMES = { ran: ['ran', 'in'], waiting: ['waits for a second admin', 'wait'], failed: ['failed', 'bad'], skipped: ['skipped', 'wait'], unknown: ['not known, the server stopped', 'quiet'] };

function tasksTable(tasks) {
  return table({
    rows: tasks, none: 'Nothing is planned.',
    columns: [
      { title: 'Name', main: true, value: (t) => t.name },
      { title: 'What it does', value: told },
      { title: 'Next', value: next, raw: (t) => t.next || '' },
      { title: 'How often', value: (t) => say(REPEATS, t.repeat) },
      { title: 'With the rights of', value: (t) => t.author },
    ],
    buttons: (t) => (can(t.method) ? [
      can('schedule.save') ? link(`#/server/schedule/${t.id}`, 'Change') : null,
      t.next || t.paused ? quick({ title: t.paused ? 'Go on' : 'Pause', method: 'schedule.pause', fixed: { id: t.id, paused: !t.paused }, done: () => (t.paused ? `${t.name} goes on.` : `${t.name} is paused.`), then: refresh }) : null,
      quick({ title: 'Delete', method: 'schedule.delete', kind: 'bare', fixed: { id: t.id }, confirm: { title: `Delete ${t.name}?`, text: 'It does not run any more.', button: 'Delete it' }, done: () => `${t.name} is deleted.`, then: refresh }),
    ].filter(Boolean) : []),
  });
}

function logTable(log) {
  return table({
    rows: log, more: 20, none: 'Nothing has run yet.',
    columns: [
      { title: 'Task', main: true, value: (r) => r.name },
      { title: 'What', value: (r) => (workOf(r.method) || { title: r.method }).title },
      { title: 'Due', value: (r) => when(r.due), raw: (r) => r.due },
      { title: 'Came of it', value: (r) => { const [text, tone] = OUTCOMES[r.outcome]; return el('span', {}, tag(text, tone), r.why ? ` ${r.why}` : null); } },
    ],
  });
}

function draw([{ tasks, log }, rotation], id) {
  if (id) {
    const task = tasks.find((one) => one.id === Number(id));
    if (!task) return empty('This task is not there any more.', link('#/server/schedule', 'All of them'));
    return section({ title: `Change ${task.name}` }, planner(task, rotation) || notice('refused', 'Your role cannot change it.'), link('#/server/schedule', 'Leave it as it is'));
  }
  const plan = planner(null, rotation);
  const view = el('div', { class: 'page' },
    section({ title: 'Planned' }, tasksTable(tasks)),
    plan ? section({ title: 'Plan something', text: 'It runs by itself with your rights. One whose time passes while the server is down is skipped.' }, plan) : null,
    section({ title: 'What ran', text: `The last ${plural(log.length, 'run')}.` }, logTable(log)));
  nameItems(view, tasks.flatMap((t) => ((t.params && t.params.items) || []).map((stack) => stack.item)));
  return view;
}

export function schedulePart(id) {
  const rotation = () => (can('challenge.show') ? read('challenge.show').then((r) => r.rotation).catch(() => []) : []);
  return load(() => Promise.all([read('schedule.list'), rotation()]), (got) => draw(got, id), { lines: 8 });
}
