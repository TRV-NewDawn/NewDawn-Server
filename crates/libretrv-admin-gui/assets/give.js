// Giving: the Give page, and the same forms for a player's own page, where the player is known.
import {
  META, action, actions, api, can, el, empty, facts, field, form, icon, link, load, nameOf, newId, notice, number, page, people, playerLink, plural, quick,
  read, refresh, section, sentence, table, toast, when, words,
} from './ui.js';

// ----- names of items ----------------------------------------------------------------------

const names = new Map();

function learn(item) {
  names.set(item.prefab, item.name || '');
}

document.addEventListener('pick', (event) => { if (event.detail.prefab) learn(event.detail); });

// The item's name, or the last part of its path in words while trvd has not told it.
export function itemName(prefab) {
  return names.get(prefab) || words(String(prefab).split('/').pop());
}

export function itemNode(prefab) {
  return el('span', { 'data-prefab': prefab }, itemName(prefab));
}

const folder = (prefab) => prefab.slice(0, prefab.lastIndexOf('/') + 1);

// Asks trvd for the names of `prefabs`, a folder at a time, and writes them into the item nodes
// in `holder` as they come.
export async function nameItems(holder, prefabs) {
  if (!can('item.search')) return;
  const unknown = () => [...new Set(prefabs)].filter((prefab) => prefab.length <= 100 && !names.has(prefab));
  const learnFrom = async (query, limit) => {
    if (!holder.isConnected) return;
    const { matches } = await read('item.search', { query, kind: 'any', limit });
    matches.forEach(learn);
    holder.querySelectorAll('[data-prefab]').forEach((node) => { node.textContent = itemName(node.dataset.prefab); });
  };
  await new Promise((done) => { setTimeout(done); });
  try {
    for (const path of new Set(unknown().map(folder).filter(Boolean))) await learnFrom(path, META.limits.item_search_max);
    for (const prefab of unknown().slice(0, 60)) await learnFrom(prefab, 1);
  } catch {
    // The names from the paths stay.
  }
}

// ----- parts the kit lacks -----------------------------------------------------------------

// `load` that can draw itself anew without the grey bars, so that what is typed beside it stays.
export function live(get, draw, options) {
  const again = async () => {
    let nodes;
    try {
      nodes = draw(await get(), again);
    } catch (error) {
      nodes = notice('refused', error.message);
    }
    node.replaceChildren(...[nodes].flat().filter(Boolean));
  };
  const node = load(get, (value) => draw(value, again), options);
  return { node, again };
}

// For a form that is drawn anew once it worked: says what it did, then runs `again`.
export function saying(done, again) {
  return { done, then: (result, params) => { toast(done(result, params)); again(); } };
}

// A form in a dialog, for one thing in a list. It closes once it worked.
export function ask(spec) {
  const id = newId('ask');
  const dialog = el('dialog', { class: 'ask', 'aria-labelledby': id });
  const inner = form({
    ...spec,
    confirm: META.destructive.includes(spec.method) ? () => null : undefined,
    then: (result, params) => {
      const said = spec.done(result, params);
      if (said instanceof Node) {
        end.lastElementChild.remove();
        end.firstElementChild.textContent = 'Close';
      } else {
        dialog.close();
        toast(said);
      }
      if (spec.then) spec.then(result, params);
    },
  });
  if (!inner) return;
  inner.prepend(el('h2', { id }, spec.title), spec.text ? el('p', {}, spec.text) : '');
  const end = inner.querySelector('.form-end');
  end.className = 'ask-buttons';
  end.prepend(el('button', { type: 'button', class: 'quiet', onclick: () => dialog.close() }, 'Cancel'));
  dialog.append(inner);
  dialog.addEventListener('close', () => dialog.remove());
  document.body.append(dialog);
  dialog.showModal();
}

// Keeps the last `count` fields of a form behind a More options button.
function fold(node, count) {
  if (!node || !count) return node;
  const inner = node.matches('form') ? node : node.querySelector('form');
  const all = [...inner.children];
  const end = all.indexOf(inner.querySelector('.form-end'));
  const kept = all.slice(end - count, end);
  const button = el('button', { type: 'button', class: 'quiet', onclick: () => show(kept[0].hidden) });
  const show = (open) => {
    kept.forEach((part) => { part.hidden = !open; });
    button.setAttribute('aria-expanded', String(open));
    button.textContent = open ? 'Fewer options' : 'More options';
  };
  // A field in there may be the one that is wrong.
  inner.addEventListener('submit', () => setTimeout(() => {
    const wrong = inner.querySelector('[hidden] [aria-invalid]');
    if (wrong) { show(true); wrong.focus(); }
  }));
  kept[0].before(el('div', { class: 'outcome' }, button));
  show(false);
  return node;
}

const whole = (spec) => ({ ...spec, fields: [...spec.fields, ...(spec.more || [])] });
const formOf = (spec) => fold(form(whole(spec)), (spec.more || []).length);
export const actionOf = (spec) => fold(action(whole(spec)), (spec.more || []).length);

// ----- what can be given -------------------------------------------------------------------
//
// Each takes {player, then}: `player` one from people(), or nothing to ask for the player.

let last;
const folk = new Map();

async function meet() {
  for (const p of await people()) folk.set(p.id, p.name);
}

function aimed({ player, then }, spec) {
  if (player) folk.set(player.id, player.name);
  return {
    ...spec,
    then,
    fixed: player ? { account: player.id } : undefined,
    fields: [...(player ? [] : [{ name: 'account', type: 'account', label: 'Player', value: last }]), ...spec.fields],
  };
}

export const arrives = (online) => (online ? 'They see it now.' : 'It is there when they next log in.');

export function itemSpec(at, prefab) {
  return aimed(at, {
    title: 'Give an item', text: 'It goes into their bag.', method: 'inventory.grant', submit: 'Give',
    fields: [
      { name: 'prefab', type: 'item', kind: 'holdable', label: 'Item', value: prefab },
      { name: 'count', type: 'int', label: 'How many', value: 1, min: 1, max: META.limits.grant_max },
    ],
    done: (r, p) => `Gave ${number(p.count)} ${itemName(p.prefab)} to ${nameOf(r.account)}. ${arrives(r.online)}`,
  });
}

export const rarityName = (name) => String(name).replace(/(\d+)$/, ' $1');
const GEAR = { melee: 'Melee weapon', fist: 'Fist weapon' };
const FROM = { amount: 'You set it', stat: 'You chose it, the amount was rolled', rolled: 'Rolled' };

function made({ made: item, account, online }) {
  learn(item);
  return el('div', { class: 'described' },
    el('p', {}, `Gave ${itemName(item.prefab)} to ${nameOf(account)}. ${arrives(online)}`),
    facts([
      ['Rarity', item.rarity === undefined ? undefined : rarityName(item.rarity)], ['Tier', item.tier], ['Level', number(item.level)],
      ['Look', item.style], ['Path', item.prefab],
    ]),
    table({
      rows: item.stats, none: 'It has no stats.',
      columns: [
        { title: 'Stat', value: (s) => words(s.stat), main: true },
        { title: 'Amount', value: (s) => number(s.amount, 3), end: true },
        { title: 'Where from', value: (s) => FROM[s.given] || s.given },
      ],
    }));
}

const STATS = { name: 'stats', type: 'stats', optional: true, help: 'An amount left empty is rolled. A percent is written as a share: 0.2 is 20%.' };
const UNCHECKED = { name: 'unchecked', type: 'bool', label: 'Skip the checks', help: 'Takes values the game would never roll.' };

export function gearSpec(at) {
  return aimed(at, {
    title: 'Give gear', text: 'A hat, face or weapon. What you leave out is rolled as a drop would be.', method: 'gear.grant', submit: 'Give',
    fields: [
      { name: 'item_type', type: 'select', label: 'Type', optional: true, placeholder: 'Any type', options: META.gear_types.map((type) => [type, GEAR[type] || words(type)]) },
      { name: 'prefab', type: 'item', kind: 'gear', label: 'Or a certain piece', optional: true },
      { name: 'rarity', type: 'select', indexed: true, optional: true, placeholder: 'Roll it', options: META.rarities.map((name, i) => [String(i), rarityName(name)]) },
      { name: 'level', type: 'int', optional: true, min: 0, max: META.limits.gear_level_max, placeholder: `0 to ${META.limits.gear_level_max}` },
    ],
    more: [
      STATS,
      { name: 'style', label: 'Look', names: 'collectable', within: 'style', optional: true, placeholder: 'equipment_weapon_bow_001[Destral].blueprint', help: 'A style of the same type of gear, by its file name.' },
      UNCHECKED,
    ],
    build: (values) => {
      if (values.item_type && values.prefab) throw new Error('Choose a type or a certain piece, not both.');
      return values;
    },
    done: made,
  });
}

export function gemSpec(at) {
  return aimed(at, {
    title: 'Give a gem', text: 'What you leave out is rolled as a drop would be.', method: 'gem.grant', submit: 'Give',
    fields: [
      { name: 'element', type: 'select', options: 'gem_elements', optional: true, placeholder: 'Any element' },
      { name: 'size', type: 'select', optional: true, placeholder: 'Either', options: META.gem_sizes.map((size) => [size, size === 'big' ? 'Big (empowered)' : 'Small']) },
      { name: 'prefab', type: 'item', kind: 'gem', label: 'Or a certain gem', optional: true },
      { name: 'level', type: 'int', optional: true, min: 1, max: META.limits.gem_level_max, placeholder: `1 to ${META.limits.gem_level_max}` },
    ],
    more: [
      { name: 'tier', type: 'int', optional: true, min: 0, max: META.limits.gem_tier_max, help: 'With a certain gem, this replaces its own tier.' },
      { name: 'ability', names: 'gem_ability', optional: true, placeholder: 'nova_stun', help: 'Of a big gem, in small letters with _ for a space.' },
      STATS,
      UNCHECKED,
    ],
    build: (values) => {
      if (values.prefab && (values.element || values.size || values.ability)) throw new Error('Choose a certain gem, or its element, size and ability, not both.');
      return values;
    },
    done: made,
  });
}

const CURRENCY = { name: 'currency', type: 'select', label: 'What', options: 'currencies' };
const AMOUNT = { name: 'amount', type: 'int', label: 'How many', min: 1, max: 2147483647 };

export function moneySpec(at) {
  return aimed(at, {
    title: 'Give credits or cubits', text: 'They go straight into their wallet.', method: 'wallet.grant', submit: 'Give',
    fields: [CURRENCY, AMOUNT],
    done: (r) => `Gave ${number(r.amount)} ${r.currency} to ${nameOf(r.account)}. ${arrives(r.online)}`,
  });
}

export function takeMoneySpec(at) {
  return aimed(at, {
    title: 'Take credits or cubits', text: 'Takes them out of the wallet, if it holds that many.', method: 'wallet.grant', submit: 'Take', danger: true,
    fields: [CURRENCY, AMOUNT],
    build: (values) => ({ ...values, amount: -values.amount }),
    confirm: (p) => ({ title: `Take ${number(-p.amount)} ${p.currency} from ${folk.get(p.account) || nameOf(p.account)}?`, text: 'They lose them at once.', button: 'Take' }),
    done: (r) => `Took ${number(-r.amount)} ${r.currency} from ${nameOf(r.account)}.`,
  });
}

export function productSpec(at) {
  let kind = 'product';
  return aimed(at, {
    title: 'Give a store product', text: 'They get all of it, as if they had bought it, and pay nothing.', method: 'store.grant', submit: 'Give',
    fields: [
      { name: 'way', type: 'select', label: 'What', options: [['product', 'A product'], ['entitlement', 'A named list']], onchange: (value) => { kind = value; }, help: 'A named list is a set of things the store knows by one name.' },
      { name: 'key', label: 'Its name in the store', names: () => kind, placeholder: 'TROVE_SOLARION_FLARE_PACK', help: 'A named list is one such as TROVE_PATRON.' },
    ],
    build: ({ way, key, ...rest }) => ({ ...rest, [way]: key }),
    done: (r) => `Gave ${r.product || r.entitlement} to ${nameOf(r.account)}. ${arrives(r.online)}`,
  });
}

export const LINES = [
  ['GiftFromTrove', 'A gift from New Dawn'], ['ThankYouForYourPatience', 'Thank you for your patience'], ['ApologyForTheBugs', 'Sorry for the bugs'],
  ['Enjoy', 'Enjoy'], ['GiftFromOperationsTeam', 'A gift from the operations team'], ['SpecialCampaignItem', 'A special campaign item'],
];
const waits = (online) => (online ? 'It waits in their Claims window now.' : 'It waits in their Claims window for when they next log in.');

export function giftSpec(at) {
  return aimed(at, {
    title: 'Give a gift to claim', text: 'It waits in their Claims window until they take it.', method: 'claims.grant', submit: 'Give',
    fields: [
      { name: 'item', type: 'item', label: 'Item' },
      { name: 'count', type: 'int', label: 'How many', value: 1, min: 1, max: META.limits.grant_max },
      { name: 'text', type: 'select', label: 'The line on it', options: LINES },
    ],
    done: (r, p) => `Gave ${number(p.count)} ${itemName(p.item)} to ${nameOf(r.account)}. ${waits(r.online)}`,
  });
}

export function readySpec(at) {
  return aimed(at, {
    title: 'Give a ready-made gift', text: 'One that the game\'s own files describe, such as tome_flux.', method: 'claims.grant', submit: 'Give',
    fields: [{ name: 'key', label: 'Its name in the game files', names: 'gift', placeholder: 'tome_flux' }],
    done: (r, p) => `Gave ${p.key} to ${nameOf(r.account)}. ${waits(r.online)}`,
  });
}

// ----- a gift for everyone -----------------------------------------------------------------

const STACKS_MAX = 10;
const PLAYERS_MAX = 20;

// A field of up to `most` rows of the same fields: {title, more, most, specs(given), given}. It
// reads as a list of the rows' values by name.
function rowsOf({ title, more: another, most, specs, given = [{}] }) {
  const list = el('div', { class: 'stat-rows' });
  const rows = [];
  const more = el('button', { type: 'button', class: 'quiet', onclick: () => add().fields[0].focus() }, another);
  const settle = () => {
    more.hidden = rows.length >= most;
    rows.forEach((row) => { row.away.hidden = rows.length === 1; });
  };
  const add = (values = {}) => {
    const fields = specs(values).map(field);
    for (const part of fields) {
      part.node.querySelector('label').className = 'unseen';
      const chosen = part.node.querySelector('.chosen');
      if (chosen) chosen.hidden = true;
    }
    const row = { fields };
    row.away = el('button', { type: 'button', class: 'bare', 'aria-label': 'Remove this one', onclick: () => {
      rows.splice(rows.indexOf(row), 1);
      row.node.remove();
      settle();
    } }, icon('close'));
    row.node = el('div', { class: fields.length > 1 ? 'stat-row' : 'stat-row alone' }, fields.map((part) => part.node), row.away);
    rows.push(row);
    list.append(row.node);
    settle();
    return row;
  };
  given.forEach(add);
  const node = el('div', { class: 'field item' }, el('label', { for: list.querySelector('input').id }, title), list, el('div', {}, more));
  return { node, read: () => {
    let wrong = null;
    const value = (part) => {
      part.say('');
      try {
        const got = part.read();
        if (got === undefined) throw new Error('This is needed.');
        return got;
      } catch (error) {
        part.say(error.message);
        wrong = wrong || part;
        return undefined;
      }
    };
    const values = rows.map((row) => Object.fromEntries(row.fields.map((part) => [part.spec.name, value(part)])));
    if (wrong) { wrong.focus(); throw new Error('One of these is not right yet.'); }
    return values;
  } };
}

// The items of one gift, each with its count.
export function stacks(given = [{}], kind = undefined) {
  return rowsOf({
    title: 'Items and how many of each', more: 'Add another item', most: STACKS_MAX, given,
    specs: (stack) => [
      { name: 'item', type: 'item', kind, label: 'Item', value: stack.item },
      { name: 'count', type: 'int', label: 'How many', value: stack.count || 1, min: 1, max: META.limits.grant_max },
    ],
  });
}

// The players that something goes to; none to ask for when the page knows the player.
function players({ player }) {
  if (player) {
    folk.set(player.id, player.name);
    return { node: null, read: () => [player.id] };
  }
  const rows = rowsOf({
    title: 'Players', more: 'Add another player', most: PLAYERS_MAX, given: [{ account: last }],
    specs: ({ account }) => [{ name: 'account', type: 'account', label: 'Player', value: account }],
  });
  return { node: rows.node, read: () => [...new Set(rows.read().map(({ account }) => account))] };
}

const called = (account) => folk.get(Number(account)) || nameOf(account);

// Makes `calls`, [{method, params, what}], one after another, and tells how each went.
async function giveAll(calls) {
  const results = [];
  for (const { method, params, what } of calls) {
    const reply = await api(method, params);
    // A claim gift to someone who may not log in is taken and given to nobody.
    const nobody = reply.ok && reply.result.accounts === 0;
    results.push({ account: params.account, what, error: reply.ok ? (nobody ? 'They may not log in, so nothing was given.' : null) : sentence(reply.error.message), result: reply.result });
  }
  return results.every((one) => one.error) ? { ok: false, error: { message: results[0].error } } : { ok: true, result: results };
}

function told(results, where) {
  const bad = results.filter((one) => one.error);
  return el('div', { class: 'described' },
    el('p', {}, bad.length ? `${plural(results.length - bad.length, 'gift')} given, ${bad.length} refused.` : `${where}`),
    el('ul', { class: 'plain-list' }, results.map((one) => el('li', {}, playerLink({ id: one.account, label: called(one.account) }, 'items'), `: ${one.what}. ${one.error || ''}`))));
}

const counted = ({ item, count }) => `${number(count)} ${itemName(item)}`;

// Several items for one or more players, into their bags.
function itemsForm(at, prefab) {
  const who = players(at);
  const picked = stacks([{ item: prefab }], 'holdable');
  const inner = form({
    title: 'Give items', method: 'inventory.grant', submit: 'Give',
    build: () => ({ accounts: who.read(), items: picked.read() }),
    send: ({ accounts, items }) => giveAll(accounts.flatMap((account) => items.map((stack) => ({
      method: 'inventory.grant', params: { account, prefab: stack.item, count: stack.count }, what: counted(stack),
    })))),
    done: (results) => told(results, results.every((one) => one.result && one.result.online) ? 'They see it now.' : 'Who is out finds it at their next login.'),
    then: at.then,
  });
  if (inner) inner.prepend(...[who.node, picked.node].filter(Boolean));
  return inner;
}

// Several items as one gift in the Claims window of one or more players.
function giftForm(at) {
  const who = players(at);
  const picked = stacks();
  const inner = form({
    title: 'Give a gift to claim', method: 'claims.grant_all', submit: 'Give',
    fields: [
      { name: 'text', type: 'select', label: 'The line on it', options: LINES },
      { name: 'days', type: 'int', label: 'Days to claim it', value: 90, min: 1, max: 365 },
    ],
    build: (values) => ({ ...values, accounts: who.read(), items: picked.read() }),
    send: ({ accounts, ...gift }) => giveAll(accounts.map((account) => ({ method: 'claims.grant_all', params: { ...gift, account }, what: gift.items.map(counted).join(', ') }))),
    done: (results) => told(results, 'It waits in their Claims window.'),
    then: at.then,
  });
  if (inner) inner.prepend(...[who.node, picked.node].filter(Boolean));
  return inner;
}

// A whole set of the highest gear and gems, which the server makes for the player's class.
export function setSpec(at) {
  return aimed(at, {
    title: 'Give a full set', text: 'The highest gear and gems, made for the class that they take it with.', method: 'claims.grant_all', submit: 'Give the set',
    fields: [
      { name: 'set', type: 'select', label: 'Made for', options: [['physical', 'Physical damage'], ['magic', 'Magic damage']] },
      { name: 'text', type: 'select', label: 'The line on it', options: LINES },
      { name: 'days', type: 'int', label: 'Days to claim it', value: 90, min: 1, max: 365 },
    ],
    done: (r, p) => (r.accounts ? `The set waits in the Claims window of ${called(p.account)}.` : `${called(p.account)} may not log in, so nothing was given.`),
  });
}

function everyone() {
  const picked = stacks();
  const listed = (items) => items.map(({ item, count }) => `${number(count)} ${itemName(item)}`).join(', ');
  const inner = form({
    title: 'Give to everyone', method: 'claims.grant_all', submit: 'Give to everyone',
    fields: [
      { name: 'text', type: 'select', label: 'The line on it', options: LINES, value: 'GiftFromOperationsTeam' },
      { name: 'days', type: 'int', label: 'Days to claim it', value: 14, min: 1, max: 365 },
    ],
    build: (values) => ({ ...values, items: picked.read() }),
    confirm: (p) => ({
      title: 'Give this to every player?', danger: false, button: 'Give to everyone',
      text: `${listed(p.items)}. Every player who may log in finds it in their Claims window for ${plural(p.days, 'day')}. This page cannot take it back.`,
    }),
    done: (r, p) => el('p', {}, `Gave ${listed(p.items)} to ${plural(r.accounts, 'player')}, ${number(r.online)} of them in now. Unclaimed, it runs out `, when(r.expires), '.'),
  });
  if (inner) inner.prepend(picked.node);
  return section({ title: 'A gift for every player', text: 'It waits in the Claims window of everyone who may log in, those who are out too.' }, inner);
}

// ----- old gear ----------------------------------------------------------------------------

// The numbers gear.restat gives stats by; operation 0 is a percent.
const STAT_BY_NUMBER = {
  0: 'Physical damage', 1: 'Magic damage', 2: 'Maximum health', 4: 'Health regen', 5: 'Energy regen', 6: 'Stability', 7: 'Critical hit', 8: 'Movement speed',
  9: 'Jump', 13: 'Magic find', 14: 'Lasermancy', 15: 'Attack speed', 22: 'Critical damage', 39: 'Light',
};
const statName = ({ stat, op }) => `${STAT_BY_NUMBER[stat] || `Stat ${stat}`}${op === 0 ? ' percent' : ''}`;

function holderNode(holder) {
  const [, kind, id, officer] = /^(account|chest|club):(\d+)(:officer)?$/.exec(holder) || [];
  if (kind === 'account') return playerLink({ id: Number(id), label: folk.get(Number(id)) }, 'items');
  if (kind === 'chest') return `Chest ${id} in a world`;
  if (kind === 'club') return [link(`#/clubs/${id}`, `Club ${id}`), officer ? ', officers\' chest' : ', club chest'];
  return holder;
}

function piecesTable(pieces) {
  return table({
    rows: pieces, more: 20, filter: true,
    columns: [
      { title: 'Piece', value: (p) => itemNode(p.prefab), main: true },
      { title: 'Whose', value: (p) => el('span', {}, holderNode(p.holder)) },
      { title: 'Rarity', value: (p) => rarityName(META.rarities[p.rarity] ?? p.rarity) },
      { title: 'Change', value: (p) => el('ul', {}, p.stats.map((s) => el('li', {}, `${statName(s)} ${number(s.before, 3)} to ${number(s.after, 3)}`))) },
    ],
  });
}

function oldGear() {
  if (!can('gear.restat')) return null;
  const holder = el('div');
  const found = ({ pieces }) => {
    if (!pieces.length) return empty('No stored gear is below the official values.');
    nameItems(holder, pieces.map((p) => p.prefab));
    return el('div', { class: 'described' },
      el('p', {}, `${plural(pieces.length, 'piece')} below the official values. Nothing has changed yet.`), piecesTable(pieces),
      el('div', {}, quick({
        title: 'Raise old gear', label: 'Raise them', kind: 'danger', method: 'gear.restat', fixed: { apply: true },
        confirm: { title: `Raise ${plural(pieces.length, 'piece')} of gear?`, text: 'The stats of players\' gear change for good. The server refuses while anyone is in a world.', button: 'Raise them' },
        done: (r) => { holder.replaceChildren(notice('done', el('p', {}, `Raised ${plural(r.pieces.length, 'piece')} to the official values.`))); },
      })));
  };
  const look = async () => {
    await meet();
    return read('gear.restat', { apply: false });
  };
  return section({
    title: 'Old gear below the official values',
    text: 'Stored gear from Radiant up can be weaker than the game\'s own numbers say. This looks through every bag and chest for it, and changes nothing until you agree.',
  }, el('div', {}, el('button', { type: 'button', class: 'quiet', onclick: () => holder.replaceChildren(load(look, found)) }, 'Look for old gear')), holder);
}

// ----- the page ----------------------------------------------------------------------------

function item(prefab) {
  return section({ title: 'Items', text: 'They go into the bag of each player.' }, itemsForm({}, prefab));
}

const KINDS = [
  ['item', 'Items', 'inventory.grant', item],
  ['gear', 'Gear', 'gear.grant', () => [section({ title: 'A hat, face or weapon', text: 'What you leave out is rolled as a drop would be.' }, formOf(gearSpec({}))), oldGear()]],
  ['gem', 'Gem', 'gem.grant', () => section({ title: 'A gem', text: 'What you leave out is rolled as a drop would be.' }, formOf(gemSpec({})))],
  ['set', 'Full set', 'claims.grant_all', () => section({ title: 'A full set of gear and gems', text: 'The highest gear and gems, made for the class that the player takes it with. It waits in their Claims window.' }, form(setSpec({})))],
  ['money', 'Credits and cubits', 'wallet.grant', () => [
    section({ title: 'Credits or cubits', text: 'The two currencies of the store. They go straight into the player\'s wallet.' }, form(moneySpec({}))),
    actions(takeMoneySpec({})),
  ]],
  ['product', 'Store product', 'store.grant', () => section({ title: 'Something from the store', text: 'The player gets all of it, as if they had bought it, and pays nothing.' }, form(productSpec({})))],
  ['gift', 'Gift to claim', 'claims.grant', () => [
    section({ title: 'A gift to claim', text: 'It waits in the Claims window of each player until they take it. A full bag is no matter.' }, giftForm({})),
    actions(readySpec({})),
  ]],
  ['everyone', 'Everyone', 'claims.grant_all', everyone],
];

// ----- giving from anywhere ----------------------------------------------------------------

const WAYS = [
  ['Items', 'inventory.grant', itemsForm],
  ['Gear', 'gear.grant', (at) => formOf(gearSpec(at))],
  ['Gem', 'gem.grant', (at) => formOf(gemSpec(at))],
  ['Full set', 'claims.grant_all', (at) => form(setSpec(at))],
  ['Credits and cubits', 'wallet.grant', (at) => form(moneySpec(at))],
  ['Store product', 'store.grant', (at) => form(productSpec(at))],
  ['Gift to claim', 'claims.grant_all', giftForm],
];
const ways = () => WAYS.filter(([, method]) => can(method));

export const canGive = () => ways().length > 0;

// The window that gives `player`, or whoever the admin chooses there, one thing after another.
export function openGive(player) {
  let gave = false;
  const id = newId('give');
  const at = { player, then: () => { gave = true; } };
  const holder = el('div');
  const choose = ([, , draw], i) => {
    buttons.forEach((button, n) => button.setAttribute('aria-pressed', String(n === i)));
    holder.replaceChildren(draw(at));
  };
  const buttons = ways().map((way, i) => el('button', { type: 'button', class: 'quiet', onclick: () => choose(way, i) }, way[0]));
  const dialog = el('dialog', { class: 'ask give', 'aria-labelledby': id },
    el('h2', { id }, player ? `Give to ${nameOf(player)}` : 'Give'), el('div', { class: 'ways' }, buttons), holder,
    el('div', { class: 'ask-buttons' }, el('button', { type: 'button', class: 'quiet', onclick: () => dialog.close() }, 'Close')));
  dialog.addEventListener('close', () => { dialog.remove(); if (gave) refresh(); });
  choose(ways()[0], 0);
  document.body.append(dialog);
  meet().catch(() => {});
  dialog.showModal();
}

function give({ what = 'item', prefab }) {
  const kinds = KINDS.filter(([, , method]) => can(method));
  const chosen = kinds.find(([key]) => key === what);
  meet().catch(() => {});
  const view = page({
    title: 'Give', lead: 'Something for one player or several, or a gift for everyone.',
    tabs: kinds.map(([key, label]) => ({ href: key === 'item' ? '#/give' : `#/give/${key}`, label, current: key === what })),
  },
  chosen ? chosen[3](prefab) : empty('There is nothing of that kind to give.', link('#/give', 'Give an item')),
  el('p', { class: 'aside' }, 'Codes that players type themselves are made under ', link('#/access/codes', 'Access'), '.'));
  view.addEventListener('change', (event) => {
    if (event.target.closest('.field.account')) last = Number(event.target.value) || undefined;
  });
  // On a phone the current tab may lie outside the bar.
  setTimeout(() => {
    const tab = view.querySelector('.tabs [aria-current]');
    if (tab) tab.parentElement.scrollLeft = tab.offsetLeft + tab.offsetWidth / 2 - tab.parentElement.clientWidth / 2;
  });
  return view;
}

export const routes = {
  'give/:what?': give,
  'give/item/:prefab': ({ prefab }) => give({ prefab }),
};

export const places = [
  { title: 'Give items', words: 'grant item several stack flux glim materials send', href: '#/give', method: 'inventory.grant' },
  { title: 'Give gear', words: 'grant weapon hat face mask sword bow staff equipment rarity stats', href: '#/give/gear', method: 'gear.grant' },
  { title: 'Give a full set of gear', words: 'grant maxed best highest gear gems physical magic build', href: '#/give/set', method: 'claims.grant_all' },
  { title: 'Give a gem', words: 'grant gem empowered lesser element tier ability', href: '#/give/gem', method: 'gem.grant' },
  { title: 'Give credits or cubits', words: 'grant money wallet currency coins take back', href: '#/give/money', method: 'wallet.grant' },
  { title: 'Give a store product', words: 'grant shop purchase pack class patron entitlement', href: '#/give/product', method: 'store.grant' },
  { title: 'Give a gift to claim', words: 'grant claim claims window template', href: '#/give/gift', method: 'claims.grant' },
  { title: 'Give a gift to everyone', words: 'grant all players claim compensation event', href: '#/give/everyone', method: 'claims.grant_all' },
  { title: 'Raise old gear to the official values', words: 'restat gear stats radiant stellar fix weak', href: '#/give/gear', method: 'gear.restat' },
];
