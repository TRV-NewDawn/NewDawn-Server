// Community goals: how each stands, and the form that sets one.
import { can, el, empty, field, form, link, load, notice, number, plural, quick, read, refresh, section, table, tag, toast, when } from './ui.js';
import { LINES, itemNode, nameItems, stacks } from './give.js';

const STATES = { planned: ['planned', 'wait'], running: ['running', 'in'], reached: ['reached', 'in'], ended: ['not reached', 'quiet'] };
const two = (n) => String(n).padStart(2, '0');

// `at` as this device's clock shows it, for a clock field.
function local(at) {
  const day = new Date(at);
  return `${day.getFullYear()}-${two(day.getMonth() + 1)}-${two(day.getDate())}T${two(day.getHours())}:${two(day.getMinutes())}`;
}

const utc = (clock) => new Date(clock).toISOString();

// The part of the form that says what players get.
function giving(gift) {
  const holder = el('div', { class: 'form' });
  let now = null;
  const show = (kind) => {
    const items = kind === 'items' ? stacks(gift?.items?.length ? gift.items : undefined) : null;
    const fields = [
      kind === 'items' ? { name: 'text', type: 'select', label: 'The line on it', options: LINES, value: gift?.text || 'GiftFromOperationsTeam' } : null,
      kind === 'template' ? { name: 'template', label: 'Gift', names: 'gift', placeholder: 'tome_flux', help: 'Its key in the game\'s own list of claims.', value: gift?.template } : null,
      kind === 'none' ? null : { name: 'everyone', type: 'select', label: 'Who gets it', options: [['no', 'Those who took part'], ['yes', 'Every player']], value: gift?.everyone ? 'yes' : 'no' },
    ].filter(Boolean).map(field);
    holder.replaceChildren(...(items ? [items.node] : []), ...fields.map((f) => f.node));
    now = { kind, items, fields };
  };
  const first = !gift ? 'none' : gift.template ? 'template' : 'items';
  const pick = field({ name: 'gift', type: 'select', label: 'Gift when it is reached', options: [['none', 'None'], ['items', 'Items'], ['template', 'A gift that the game defines']], value: first, onchange: show });
  show(first);
  return { node: el('div', { class: 'form' }, pick.node, holder), read: () => {
    if (now.kind === 'none') return {};
    const given = now.items ? { items: now.items.read() } : {};
    for (const f of now.fields) {
      f.say('');
      const value = f.read();
      if (value === undefined) { f.say('This is needed.'); f.focus(); throw new Error('The gift is not right yet.'); }
      given[f.spec.name] = value;
    }
    return { gift: { ...given, everyone: given.everyone === 'yes' } };
  } };
}

function editor(goal, counts) {
  if (!can('goals.save')) return null;
  const begun = goal && goal.state !== 'planned';
  const reached = goal && goal.state === 'reached';
  const gift = reached ? null : giving(goal?.gift);
  const inner = form({
    title: goal ? `Change ${goal.title}` : 'Set a goal', method: 'goals.save', submit: goal ? 'Save it' : 'Set it',
    fields: [
      { name: 'title', label: 'Name', max: 80, value: goal?.title, help: 'Everyone sees it on the website and in chat.' },
      { name: 'text', type: 'long', label: 'More about it', max: 300, optional: true, value: goal?.text },
      ...(begun ? [] : [{ name: 'counts', type: 'select', label: 'What is counted', options: counts.map(({ name, unit }) => [name, unit]), value: goal?.counts }]),
      ...(reached ? [] : [{ name: 'target', type: 'int', label: 'How many', min: 1, max: 1e12, value: goal?.target }]),
      ...(begun ? [] : [{ name: 'starts', type: 'clock', label: 'Begins', optional: true, value: goal ? local(goal.starts) : undefined, help: 'By this device\'s clock. Now when empty.' }]),
      ...(reached ? [] : [
        { name: 'ends', type: 'clock', label: 'Ends', value: goal ? local(goal.ends) : undefined, help: 'By this device\'s clock.' },
        { name: 'least', type: 'int', label: 'What a player adds at least to have taken part', min: 1, max: 1e12, value: goal?.least || 1 },
      ]),
    ],
    build: (values) => {
      const params = { ...values };
      if (goal) params.id = goal.id;
      if (begun) params.counts = goal.counts;
      if (params.starts) params.starts = utc(params.starts);
      if (reached) return { ...params, target: goal.target, ends: goal.ends, least: goal.least, ...(goal.gift ? { gift: goal.gift } : {}) };
      return { ...params, ends: utc(params.ends), ...gift.read() };
    },
    done: () => 'The goal is saved.',
    then: () => { if (goal) { toast('The goal is saved.'); location.hash = '#/worlds/goals'; } else refresh(); },
  });
  if (gift) inner.querySelector('.form-end').before(gift.node);
  return inner;
}

function given(goal) {
  if (!goal.gift) return 'None';
  const what = goal.gift.template || goal.gift.items.map(({ item, count }, i) => [i ? ', ' : null, `${number(count)} `, itemNode(item)]);
  const who = goal.gift.everyone ? 'every player' : 'those who took part';
  const got = goal.state !== 'reached' ? '' : goal.paid ? `, given to ${plural(goal.gifts, 'player')}` : `, given to ${plural(goal.gifts, 'player')} so far`;
  return el('span', {}, what, ` for ${who}${got}`);
}

function goalsTable(goals) {
  return table({
    rows: goals, none: 'There is no goal yet.', more: 20,
    columns: [
      { title: 'Goal', main: true, value: (g) => g.title },
      { title: 'State', value: (g) => tag(...STATES[g.state]), raw: (g) => g.state },
      { title: 'Counted', value: (g) => `${number(g.counted)} of ${number(g.target)} ${g.unit} (${Math.min(100, Math.floor(g.counted * 100 / g.target))}%)`, raw: (g) => g.counted / g.target },
      { title: 'Took part', value: (g) => number(g.players), raw: (g) => g.players },
      { title: 'From', value: (g) => when(g.starts), raw: (g) => g.starts },
      { title: 'Until', value: (g) => when(g.reached || g.ends), raw: (g) => g.reached || g.ends },
      { title: 'Gift', value: given },
    ],
    buttons: (g) => [
      can('goals.save') ? link(`#/worlds/goals/${g.id}`, 'Change') : null,
      quick({
        title: 'Delete', method: 'goals.delete', kind: 'bare', fixed: { id: g.id },
        confirm: { title: `Delete ${g.title}?`, text: g.state === 'reached' && g.gift && !g.paid ? 'Players who do not have its gift yet get none.' : 'What was counted for it is gone.', button: 'Delete it' },
        done: () => `${g.title} is deleted.`, then: refresh,
      }),
    ].filter(Boolean),
  });
}

function draw({ goals, counts }, id) {
  if (id) {
    const goal = goals.find((one) => one.id === Number(id));
    if (!goal) return empty('This goal is not there any more.', link('#/worlds/goals', 'All of them'));
    return section({ title: `Change ${goal.title}`, text: goal.state === 'planned' ? '' : 'What it counts stays as it is, as it has begun.' },
      editor(goal, counts) || notice('refused', 'Your role cannot change it.'), link('#/worlds/goals', 'Leave it as it is'));
  }
  const set = editor(null, counts);
  const view = el('div', { class: 'page' },
    section({ title: 'Goals' }, goalsTable(goals)),
    set ? section({ title: 'Set a goal', text: 'It counts what all players do from its begin to its end, about every 15 seconds. Chat tells when it begins, at each quarter and when it is reached.' }, set) : null);
  nameItems(view, goals.flatMap((g) => (g.gift?.items || []).map((stack) => stack.item)));
  return view;
}

export function goalsPart(id) {
  return load(() => read('goals.list'), (got) => draw(got, id), { lines: 6 });
}
