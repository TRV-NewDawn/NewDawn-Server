// Players: everyone with an account, trades and the Marketplace, and a page for
// each player.
import {
  WHY,
  action, actions, activity, api, bytes, can, columns, duration, el, empty, facts, field, form, go, link, load, nameOf, notice, number,
  page, people, playerLink, plural, quick, read, refresh, saveFile, secret, section, sentence, table, tag, toast, when, words, worlds,
} from './ui.js';
import { kindOf } from './overview.js';
import * as items from './items.js';
import * as progress from './progress.js';
import { inboxPage } from './inbox.js';
import { timeline } from './timeline.js';
import { writeMail } from './mail.js';
import { linksPage, mapLink } from './links.js';
import { nameStyle } from './namestyle.js';

// libretrv-admin's own bounds, which META.limits does not hold.
const MINUTES_MAX = 525600;
const REASON_MAX = 200;
const NOTE_MAX = 500;
const LINE_MAX = 200;
const NAME_MAX = 19;
const CODE_DAYS_MAX = 365;
const UNUSED_DAYS_MIN = 30;

// ----- small parts -------------------------------------------------------------------------

// One read shared by the parts of a page; a failed one is asked again.
function once(get) {
  let held = null;
  return () => {
    if (!held) held = get().catch((error) => { held = null; throw error; });
    return held;
  };
}

// The `done` of an act that takes a player out of where they are. The game needs a second for it,
// so the page is drawn once more after that, unless the admin went elsewhere meanwhile.
function settled(p, say) {
  return (...given) => {
    const at = location.hash;
    if (p.session) setTimeout(() => { if (location.hash === at) refresh(); }, 1200);
    return say(...given);
  };
}

function lines(...parts) {
  return el('div', {}, parts.filter(Boolean).map((part) => el('div', {}, part)));
}

// A tag as wide as its words: straight in a table cell it fills the row on a phone.
function tagged(text, tone) {
  return el('span', {}, tag(text, tone));
}

function spaced(...parts) {
  return el('div', { class: 'part' }, parts);
}

const itemNames = new Map();

// The game's name for an item, asked of the server once. `name` stays null when it has none.
function askName(prefab) {
  if (!itemNames.has(prefab)) {
    const asked = { name: null, done: Promise.resolve() };
    itemNames.set(prefab, asked);
    if (can('item.search')) {
      asked.done = read('item.search', { query: prefab, kind: 'any', limit: 10 }).then(({ matches }) => {
        asked.name = (matches.find((m) => m.prefab === prefab) || {}).name || null;
      }, () => { itemNames.delete(prefab); });
    }
  }
  return itemNames.get(prefab);
}

// An item by the game's name for it: the last word of its path until the server has told it.
export function itemName(prefab) {
  const asked = askName(prefab);
  const node = el('span', { title: prefab }, asked.name || words(prefab.split('/').pop()));
  if (!asked.name) asked.done.then(() => { if (asked.name) node.textContent = asked.name; });
  return node;
}

// Has the names of `prefabs` before a table is drawn, whose filter then finds them.
export function nameAll(prefabs) {
  return Promise.all([...new Set(prefabs)].map((prefab) => askName(prefab).done));
}

function stack(prefab, count) {
  return el('span', {}, `${number(count)} `, itemName(prefab));
}

export function stacks(gave) {
  return gave.length ? lines(...gave.map((s) => stack(s.prefab, s.count))) : 'nothing';
}

function signingUp(p) {
  return (p.login || '').endsWith(' (signing up)');
}

// A Network player's login name here is made up, and nobody uses it.
function loginName(p) {
  if (p.on_network) return '';
  return (p.login || '').replace(/ \(signing up\)$/, '');
}

// An account without a name yet goes by its login name.
function called(p) {
  return p.label || loginName(p) || `Account ${p.id}`;
}

// Whether trvd refuses their login until their import is skipped or called off.
function importHolds(p) {
  return ['never', 'armed'].includes(p.import_state);
}

// The account of `ref` (an id, or the {id, label} of a result) by the name it has in `all`.
export function named(all, ref) {
  const { id, label = null } = typeof ref === 'object' ? ref : { id: ref };
  const p = all.find((one) => one.id === id);
  return { id, label: p ? called(p) : label };
}

function lit(p) {
  return el('span', { class: p.session ? 'part-actions in' : 'part-actions' }, el('span', { class: 'lamp', 'aria-hidden': 'true' }), p.name);
}

function since(session) {
  return duration((Date.now() - new Date(session.connected_since)) / 1000);
}

// On a phone the tabs run past the edge: brings the open one in sight.
function showTab(view) {
  requestAnimationFrame(() => {
    const tab = view.querySelector('.tabs [aria-current="page"]');
    if (tab) tab.parentNode.scrollLeft += tab.getBoundingClientRect().left - tab.parentNode.getBoundingClientRect().left - 40;
  });
}

// ----- the area's pages --------------------------------------------------------------------

const TRADES = ['trade.list', 'trade.history', 'market.list'];

const INBOX = ['appeals.list', 'reports.list'];

export function areaPage(title, lead, current, ...children) {
  const tabs = [
    { href: '#/players', label: 'Everyone' },
    can('sanctions.list') ? { href: '#/players/held', label: 'Bans and mutes' } : null,
    INBOX.some(can) ? { href: '#/players/reports', label: 'Inbox' } : null,
    can('bugs.list') ? { href: '#/players/bugs', label: 'Bug reports' } : null,
    can('watch.list') ? { href: '#/players/watch', label: 'Watch' } : null,
    can('watch.links') ? { href: '#/players/links', label: 'Links' } : null,
    TRADES.some(can) ? { href: '#/players/trades', label: can('market.list') ? 'Trades and market' : 'Trades' } : null,
  ].filter(Boolean).map((tab) => ({ ...tab, current: tab.href === current }));
  const view = page({ title, lead, tabs }, children);
  const inbox = view.querySelector('.tabs a[href="#/players/reports"]');
  if (inbox) Promise.all(INBOX.filter(can).map((method) => read(method, { all: false }))).then((lists) => {
    const open = lists.flat().length;
    if (open) inbox.append(` (${number(open)})`);
    showTab(view);
  }, () => {});
  showTab(view);
  return view;
}

const NEW_DAYS = 7;
const AWAY_DAYS = 30;

function daysSince(at) {
  return (Date.now() - new Date(at)) / 86400000;
}

function stateOf(p) {
  if (p.banned) return tagged('Banned', 'bad');
  if (!p.allowed) return tagged('Denied', 'bad');
  if (p.on_network === false) return tagged('Not on the Network');
  if (signingUp(p)) return tagged('Signing up');
  if (p.waiting) return tagged('Waiting for approval');
  if (importHolds(p)) return tagged('Waiting for an import');
  if (p.waiting === null) return 'Allowed, approval did not load';
  return el('span', { class: 'usual' }, 'Allowed');
}

// Every account as this area shows it: `name` never empty, and `waiting` for a sign-up that an admin
// has yet to approve, null when that did not load.
async function everyone() {
  const [all, pending] = await Promise.all([people(), can('account.pending') ? read('account.pending').catch(() => null) : []]);
  const waiting = new Set((pending || []).map((one) => one.account));
  return all.map((p) => ({ ...p, name: called(p), waiting: pending && waiting.has(p.id) }))
    .sort((a, b) => (!a.session - !b.session) || a.name.localeCompare(b.name));
}

// The characters of each player in `all`, with those of one Network account together.
function byPlayer(all) {
  const players = new Map();
  for (const p of all) {
    const key = p.first_character ?? p.id;
    players.set(key, [...(players.get(key) || []), p]);
  }
  return [...players].map(([id, characters]) => ({ id, characters: characters.sort((a, b) => a.id - b.id) }));
}

// A player goes by their first character that has a name.
function accountName({ id, characters }) {
  const first = characters.find((p) => p.id === id);
  return (first && first.label ? first : characters.find((p) => p.label) || characters[0]).name;
}

// The player of the account `ref` in `all`, with all their characters.
function playerOf(all, ref) {
  const { id } = typeof ref === 'object' ? ref : { id: ref };
  return byPlayer(all.map((p) => ({ ...p, name: called(p) }))).find((player) => player.characters.some((p) => p.id === id));
}

// A player of the Network by their first character, and anyone else by their own name.
export function playerName(all, ref) {
  const player = playerOf(all, ref);
  if (!player) return nameOf(named(all, ref));
  return player.characters[0].on_network ? `${accountName(player)}'s account` : player.characters[0].name;
}

export function playerLinkOf(all, ref) {
  const player = playerOf(all, ref);
  if (!player) return playerLink(named(all, ref));
  return link(player.characters[0].on_network ? `#/players/of/${player.id}` : `#/players/${player.characters[0].id}`, playerName(all, ref));
}

// Why `alt` may be the same person.
function shares(alt) {
  return [alt.pcs ? (alt.pcs > 1 ? `${number(alt.pcs)} shared PCs` : 'the same PC') : null, alt.shared ? plural(alt.shared, 'shared address', 'shared addresses') : null].filter(Boolean).join(', ');
}

const latest = (times) => times.filter(Boolean).sort().pop() || null;

// The list of players, each with all their characters.
function playersTable(all) {
  const rows = byPlayer(all).map((player) => ({ ...player, name: `${accountName(player)}'s account`, session: player.characters.some((p) => p.session) }))
    .sort((a, b) => (!a.session - !b.session) || a.name.localeCompare(b.name));
  const any = (test) => (player) => player.characters.some(test);
  const last = (player) => latest(player.characters.map((p) => p.last_login));
  const joined = (player) => player.characters.map((p) => p.created_at).filter(Boolean).sort()[0] || null;
  return table({
    rows, filter: true, compact: true, open: (player) => `#/players/of/${player.id}`,
    none: 'Nobody has an account yet. Players show here once they have signed up.',
    views: [
      ['In now', any((p) => p.session)],
      ['Banned', any((p) => p.banned)],
      ['Shares a PC with another player', any((p) => p.shares_pc)],
      [`New in the last ${NEW_DAYS} days`, (player) => daysSince(joined(player)) <= NEW_DAYS],
      [`Away for ${AWAY_DAYS} days or more`, (player) => !player.session && daysSince(last(player) || joined(player)) >= AWAY_DAYS],
    ],
    columns: [
      { title: 'Player', main: true, value: (player) => (player.characters.some((p) => p.shares_pc) ? el('span', { class: 'part-actions' }, lit(player), tag('Shares a PC')) : lit(player)), raw: (player) => player.name },
      { title: 'Characters', value: (player) => player.characters.map((p) => p.name).join(', ') },
      { title: 'Where', value: (player) => player.characters.filter((p) => p.session).map((p) => `${p.name}: ${p.session.world || 'on the way'}`).join(', ') || 'Out' },
      { title: 'Last login', wide: true, value: (player) => when(last(player)), raw: (player) => last(player) && new Date(last(player)) },
      { title: 'Joined', wide: true, value: (player) => when(joined(player)) },
      { title: 'State', side: true, value: (player) => stateOf(player.characters.find((p) => p.banned || !p.allowed || p.waiting || importHolds(p)) || player.characters[0]) },
    ],
  });
}

// One player of the Network: every character they have here. What they sign in with is the
// Network's alone.
function accountPage({ id }) {
  const get = async () => {
    const all = await everyone();
    const player = byPlayer(all).find((one) => one.id === Number(id));
    if (!player) return null;
    const about = can('account.about') ? await Promise.all(player.characters.map((p) => read('account.about', { account: p.id }).catch(() => null))) : [];
    const record = can('account.record') ? await read('account.record', { account: player.id }).catch(() => null) : null;
    return { ...player, all, record, characters: player.characters.map((p, i) => ({ ...p, about: about[i] || null })) };
  };
  const draw = (player) => {
    if (!player) {
      view.querySelector('h1').textContent = 'No such player';
      return empty(`No player has the number ${id}.`, link('#/players', 'See everyone'));
    }
    const title = `${accountName(player)}'s account`;
    view.querySelector('h1').textContent = title;
    if (view.isConnected) document.title = `${title}, New Dawn admin`;
    const { characters } = player;
    const sum = (of) => characters.reduce((all, p) => all + (p.about ? p.about[of] : 0), 0);
    const known = characters.some((p) => p.about);
    const best = (p) => p.about && p.about.classes[0];
    return el('div', { class: 'page' },
      section({}, facts([
        ['Characters', number(characters.length)],
        ['In the game', characters.filter((p) => p.session).map((p) => p.name).join(', ') || 'nobody'],
        ['Last login', when(latest(characters.map((p) => p.last_login)))],
        known ? ['Credits in all', number(sum('credits'))] : null,
        known ? ['Cubits in all', number(sum('cubits'))] : null,
        ['Banned', characters.some((p) => p.banned) ? tagged('Banned, with every character', 'bad') : 'no'],
      ])),
      section({ title: 'Characters' }, table({
        rows: characters, open: (p) => `#/players/${p.id}`,
        columns: [
          { title: 'Character', main: true, value: lit },
          { title: 'Where', value: (p) => (p.session ? `${p.session.world || 'On the way'}, ${since(p.session)}` : 'Out') },
          known ? { title: 'Highest class', value: (p) => (best(p) ? `${progress.className(best(p).class)} ${best(p).level}` : 'none yet'), raw: (p) => (best(p) ? best(p).level : 0) } : null,
          known ? { title: 'Credits', end: true, value: (p) => (p.about ? number(p.about.credits) : ''), raw: (p) => p.about && p.about.credits } : null,
          known ? { title: 'Cubits', end: true, value: (p) => (p.about ? number(p.about.cubits) : ''), raw: (p) => p.about && p.about.cubits } : null,
          { title: 'Last login', wide: true, value: (p) => when(p.last_login), raw: (p) => p.last_login && new Date(p.last_login) },
          { title: 'Joined', wide: true, value: (p) => when(p.created_at) },
          { title: 'State', side: true, value: stateOf },
        ].filter(Boolean),
      })),
      player.record ? section({ title: 'Maybe the same person', text: 'Other players who were on the same PC or address. This is a hint, not proof: families share both.' },
        table({
          rows: player.record.alts, none: player.record.address_days ? 'Nobody else was on their PC or address.' : 'Not known, addresses and PCs are not kept.',
          columns: [
            { title: 'Player', main: true, value: (alt) => playerLinkOf(player.all, alt.account) },
            { title: 'Why', value: shares },
            { title: 'Last there', value: (alt) => when(alt.last_seen), raw: (alt) => new Date(alt.last_seen) },
          ],
        }),
        can('watch.links') ? el('p', {}, mapLink(player.id)) : null) : null);
  };
  const view = page({
    title: 'Player', lead: 'All characters of one Network account on this server. A ban of one holds for all of them.',
    back: { href: '#/players', label: 'Players' },
  }, load(get, draw, { lines: 5 }));
  return view;
}

function listPage({ section: part } = {}) {
  const wanted = part && SECTIONS.find((s) => s.key === part);
  const draw = (all) => table({
    rows: all, filter: true, compact: true,
    open: (p) => `#/players/${p.id}${wanted ? `/${wanted.key}` : ''}`,
    none: 'Nobody has an account yet. Players show here once they have signed up.',
    views: [
      ['In now', (p) => p.session],
      ['Banned', (p) => p.banned],
      [`New in the last ${NEW_DAYS} days`, (p) => daysSince(p.created_at) <= NEW_DAYS],
      [`Away for ${AWAY_DAYS} days or more`, (p) => !p.session && daysSince(p.last_login || p.created_at) >= AWAY_DAYS],
    ],
    columns: [
      { title: 'Player', main: true, value: lit },
      { title: 'Where', value: (p) => (p.session ? `${p.session.world || 'On the way'}, ${since(p.session)}` : 'Out') },
      all.some((p) => p.login) ? { title: 'Login name', value: loginName } : null,
      { title: 'Last login', wide: true, value: (p) => when(p.last_login), raw: (p) => p.last_login && new Date(p.last_login) },
      { title: 'Joined', wide: true, value: (p) => when(p.created_at) },
      { title: 'State', side: true, value: stateOf },
    ].filter(Boolean),
  });
  const drawAll = (all) => {
    const local = all.filter((p) => p.on_network === false);
    const theirs = all.filter((p) => p.on_network !== false);
    // Where one character has to be chosen, each stands for itself.
    const shown = !wanted && theirs.some((p) => p.on_network) ? playersTable(theirs) : draw(theirs);
    if (!local.length) return shown;
    return el('div', { class: 'page' },
      shown,
      section({ title: 'Not on the Network', text: 'Accounts made here. Nobody can play them until their player connects a Network account in the launcher.' }, draw(local)));
  };
  return areaPage('Players', wanted ? `Choose whose ${wanted.label.toLowerCase()} page to open.` : null, '#/players',
    load(everyone, drawAll, { lines: 8 }),
    wanted ? null : actions(unusedNames()));
}

function unusedNames() {
  return {
    title: 'Free unused names', text: 'Finds players who have not logged in for a long time, so that others can take their names.',
    method: 'account.reclaim_names', submit: 'Find them', danger: false,
    fields: [{ name: 'days', type: 'int', label: 'Days without a login', value: 365, min: UNUSED_DAYS_MIN }],
    done: (found) => {
      if (!found.accounts.length) return `No name has gone unused for ${plural(found.days, 'day')}.`;
      const count = plural(found.accounts.length, 'name');
      return [
        el('p', {}, `${count} unused for ${plural(found.days, 'day')} or more. Nothing has changed yet.`),
        el('ul', { class: 'plain-list' }, found.accounts.map((a) => el('li', {}, playerLink(a)))),
        quick({
          title: 'Free unused names', label: `Free ${count}`, kind: 'danger', method: 'account.reclaim_names', fixed: { days: found.days, apply: true },
          confirm: { title: `Free ${count}?`, text: 'Anyone can take a freed name from now on. Whoever had it chooses a new one at their next login.', button: `Free ${count}` },
          done: (freed) => `Freed ${plural(freed.accounts.length, 'name')}.`, then: refresh,
        }),
      ];
    },
  };
}

// ----- bans and mutes ----------------------------------------------------------------------

function heldTable([held, all]) {
  const who = (s) => nameOf(named(all, s.account));
  const what = (s) => (s.channel ? `${KINDS[s.kind].noun}, ${CHANNELS[s.channel] || s.channel} chat` : KINDS[s.kind].noun);
  return table({
    rows: held, filter: true, none: 'Nobody is banned, muted or kept from trading.', open: (s) => `#/players/${s.account.id}/moderation`,
    columns: [
      { title: 'Player', main: true, value: who },
      { title: 'What', value: what },
      { title: 'Why', value: (s) => s.reason },
      { title: 'By', value: (s) => (s.author ? author(s.author, all) : 'not recorded') },
      { title: 'Since', value: (s) => when(s.created_at) },
      { title: 'Until', value: (s) => when(s.ends_at, 'for good') },
    ],
    buttons: can('sanctions.lift') ? (s) => quick({
      title: `${KINDS[s.kind].undo} on ${who(s)}`, label: 'End it', method: 'sanctions.lift', fixed: { id: s.id },
      confirm: { text: `${what(s)}: ${sentence(s.reason)}`, button: KINDS[s.kind].undo, danger: false },
      done: () => `The ${KINDS[s.kind].noun.toLowerCase()} on ${who(s)} is lifted.`, then: refresh,
    }) : null,
  });
}

function heldPage() {
  return areaPage('Bans and mutes', 'Every ban, mute and trade block that holds now.', '#/players/held',
    load(() => Promise.all([read('sanctions.list'), people()]), heldTable, { lines: 6 }));
}

// ----- bug reports -------------------------------------------------------------------------

const BUG_STATES = { open: ['Open', 'wait'], fixed: ['Fixed', 'quiet'], closed: ['Closed', 'quiet'] };
const ANSWER_MAX = 300;

function bugsTable(rows, none) {
  return table({
    rows, none, filter: true, open: (b) => `#/players/bugs/${b.id}`,
    columns: [
      { title: 'What happened', main: true, value: (b) => b.said },
      { title: 'Sent', value: (b) => when(b.created_at) },
      { title: 'State', value: (b) => tag(...BUG_STATES[b.state]) },
    ],
  });
}

function bugPage(id) {
  const draw = (bug) => [
    section({ title: 'What happened' },
      el('pre', {}, bug.said),
      el('p', { class: 'aside' }, 'Sent ', when(bug.created_at), bug.changed_at ? [', set ', when(bug.changed_at)] : null, '. ', tag(...BUG_STATES[bug.state]))),
    can('bugs.set') ? section({ title: 'Answer it', text: 'The player sees the state and the answer in the launcher.' },
      form({
        title: 'Save the answer', method: 'bugs.set', submit: 'Save', fixed: { id: bug.id },
        fields: [
          { name: 'state', label: 'State', type: 'choice', value: bug.state, options: [['open', 'Open', 'It is still to be done.'], ['fixed', 'Fixed', 'It works again, or will with the next update.'], ['closed', 'Closed', 'Nothing will be done about it.']] },
          { name: 'answer', label: 'Answer', optional: true, value: bug.answer || undefined, max: ANSWER_MAX },
        ],
        done: () => 'Saved.', then: refresh,
        extra: quick({ title: 'Delete the report', label: 'Delete', kind: 'danger', method: 'bugs.delete', fixed: { id: bug.id }, done: () => 'The report is deleted.', then: () => go('#/players/bugs') }),
      })) : null,
    section({ title: 'Log and details', text: 'What the launcher put to it, as the player saw it before sending.' }, bug.details ? el('pre', { tabindex: 0 }, bug.details) : empty('The player sent none.')),
  ];
  return areaPage(`Bug report ${id}`, 'A player sent it from the launcher. It names no account.', '#/players/bugs',
    load(() => read('bugs.show', { id: Number(id) }), draw));
}

function bugsPage({ show }) {
  if (show && show !== 'all') return bugPage(show);
  const all = show === 'all';
  return areaPage('Bug reports', 'What players sent from the launcher. A report is kept for 180 days.', '#/players/bugs',
    section({ title: all ? 'All' : 'Open', actions: [link(all ? '#/players/bugs' : '#/players/bugs/all', all ? 'Show open ones only' : 'Show fixed and closed ones too')] },
      load(() => read('bugs.list', { all }), (rows) => bugsTable(rows, all ? 'No report is kept.' : 'No report is open.'))));
}

// ----- what the server saw of players ------------------------------------------------------

const STRENGTHS = { strong: ['Strong', 'bad'], medium: ['Medium'], weak: ['Weak'], notice: ['Not their doing'] };
const FAR = { teleport: 'by up to', speed: 'by up to', reach: 'from up to' };
const GAIN_DAYS = 7;
const WATCH_DAYS = 3650;

function seenText(s) {
  const far = s.blocks && FAR[s.kind] ? `, ${FAR[s.kind]} ${plural(Math.max(1, Math.round(s.blocks)), 'block')}` : '';
  return `${s.what}${s.detail ? ` (${s.detail})` : ''}${far}`;
}

function strengthOf({ strength }) {
  return STRENGTHS[strength] ? tagged(...STRENGTHS[strength]) : words(strength);
}

function besideBanned(banned, all) {
  return ['Logged in from an address of a banned player, ', banned.flatMap((one, i) => [i ? ', ' : '', playerLink(named(all, one))])];
}

function reviewed(review, all) {
  return el('p', { class: 'aside' }, `Reviewed as ${review.verdict} by `, author(review.author, all), ' ', when(review.at), review.note ? `. ${sentence(review.note)}` : '.');
}

function watchTable([{ accounts, signal_days: days }, all]) {
  return table({
    rows: accounts, filter: true, open: (w) => `#/players/${w.account.id}/moderation`,
    none: days ? 'Nothing to look at. The server has seen no player do what a fair one does not.' : 'The server is set to keep nothing here (admin.signal_days).',
    columns: [
      { title: 'Player', main: true, value: (w) => nameOf(named(all, w.account)) },
      { title: 'What was seen', value: (w) => lines(...w.signals.map((s) => `${seenText(s)}, ${plural(s.count, 'time')}`), ...(w.beside_banned.length ? [besideBanned(w.beside_banned, all)] : [])) },
      { title: 'Last', value: (w) => (w.signals.length ? when(w.signals.map((s) => s.last_at).sort().pop()) : '') },
      { title: 'Evidence', side: true, value: (w) => (w.banned ? tagged('Banned', 'bad') : w.signals.length ? strengthOf(w.signals[0]) : tagged('Medium')) },
    ],
  });
}

function gainsTable([gains, all]) {
  return table({
    rows: gains, filter: true, more: 10, none: `Nobody gained an item from play in the last ${plural(GAIN_DAYS, 'day')}.`, open: (g) => `#/players/${g.account.id}/items`,
    columns: [
      { title: 'Player', main: true, value: (g) => nameOf(named(all, g.account)) },
      { title: 'Item', value: (g) => itemName(g.item) },
      { title: 'Gained', end: true, value: (g) => number(g.gained) },
      { title: 'The others', value: (g) => (g.others ? `${plural(g.others, 'player')}, typically ${number(g.median)}` : 'nobody else gained it') },
    ],
  });
}

function watchPage({ show }) {
  const all = show === 'all';
  return areaPage('Watch', 'What players\' games did that a fair one does not. Lag and faults of the server cause some of it, so look before you act. The server never bans anyone for it.', '#/players/watch',
    section({ title: 'The last 7 days', actions: [link(all ? '#/players/watch' : '#/players/watch/all', all ? 'Hide reviewed ones' : 'Show reviewed ones too')] },
      load(() => Promise.all([read('watch.list', { days: 7, all }), people()]), watchTable)),
    can('watch.gains') ? section({ title: 'Largest gains from play', text: 'Who gained far more of an item than the others did, with what they used taken off. Playing a lot does this too.' },
      load(async () => {
        const [gains, players] = await Promise.all([read('watch.gains', { days: GAIN_DAYS, limit: 50 }), people()]);
        await nameAll(gains.map((g) => g.item));
        return [gains, players];
      }, gainsTable)) : null);
}

// What was seen of one player, and the review of it.
function watchPart(p, [shown, all]) {
  const { signals, beside_banned: banned, review } = shown;
  const table_ = table({
    rows: signals, more: 10, none: shown.signal_days ? `Nothing in the last ${plural(shown.signal_days, 'day')}.` : 'The server is set to keep nothing here (admin.signal_days).',
    columns: [
      { title: 'What was seen', main: true, value: seenText },
      { title: 'Times', end: true, value: (s) => number(s.count) },
      { title: 'World', value: (s) => s.world || '' },
      { title: 'Last', value: (s) => when(s.last_at) },
      { title: 'Evidence', side: true, value: (s) => (s.counts ? strengthOf(s) : 'Too little to count') },
    ],
  });
  return spaced(
    review ? reviewed(review, all) : null,
    banned.length ? el('p', { class: 'aside' }, besideBanned(banned, all), '. It may be one person, or people in one home.') : null,
    table_,
    signals.length || banned.length ? actions({
      title: 'Review it', text: 'Takes them off the Watch page until something new is seen. It does not ban them.', method: 'watch.review', fixed: { account: p.id }, submit: 'Keep the review',
      fields: [
        { name: 'verdict', label: 'What it was', type: 'select', options: [['harmless', 'Harmless, such as lag'], ['cheating', 'Cheating']], value: 'harmless' },
        { name: 'note', label: 'Why', max: NOTE_MAX, optional: true, recall: 'review', placeholder: 'Watched them play, it was lag' },
      ],
      done: () => 'Review kept.', then: refresh,
    }) : null,
  );
}

// ----- trades and the Marketplace ----------------------------------------------------------

const SIDES = { offering: 'still choosing', locked_in: 'locked in', accepted: 'accepted' };
const LISTINGS = { open: 'For sale', expired: 'Ended unsold', sold: 'Sold', revoked: 'Taken down' };

// The two sides of a trade, `id`'s first.
function sidesOf(pair, id) {
  return id !== undefined && pair[1].account.id === id ? [pair[1], pair[0]] : pair;
}

function tradesNow([posts, all], id) {
  const rows = posts.flatMap((post) => post.trades.map((trade) => ({ post, trade, sides: sidesOf(trade.sides.map((s) => ({ ...s, account: named(all, s.account) })), id) })))
    .filter((row) => id === undefined || row.sides.some((s) => s.account.id === id));
  const offer = (side) => `${side.offered ? plural(side.offered, 'stack') : 'nothing yet'}, ${SIDES[side.state] || words(side.state)}`;
  const waiting = id === undefined ? posts.filter((post) => post.pending) : [];
  return spaced(
    rows.length || !waiting.length ? table({
      rows, none: 'Nobody is trading right now. A trade shows here while two players swap items at a trading post.',
      columns: [
        { title: 'Player', main: true, value: (row) => playerLink(row.sides[0].account) },
        { title: 'Offers', value: (row) => offer(row.sides[0]) },
        { title: 'Other player', value: (row) => playerLink(row.sides[1].account) },
        { title: 'Offers in return', value: (row) => offer(row.sides[1]) },
        { title: 'World', value: (row) => link(`#/worlds/${row.post.world}`, row.post.world_name) },
        { title: 'Last change', value: (row) => `${duration(row.trade.idle_s)} ago`, raw: (row) => row.trade.idle_s, unit: 'seconds ago' },
      ],
    }) : null,
    waiting.map((post) => el('p', { class: 'aside' }, `${plural(post.pending, 'player')} at a trading post in ${post.world_name}, waiting for someone to trade with.`)),
  );
}

async function readTrades(params) {
  const [rows, all] = await Promise.all([read('trade.history', params), people()]);
  await nameAll(rows.flatMap((row) => row.gave.flat()).map((s) => s.prefab));
  return [rows, all];
}

async function readListings(params) {
  const [listings, all] = await Promise.all([read('market.list', params), people()]);
  await nameAll(listings.map((l) => l.prefab));
  return [listings, all];
}

function finishedTrades([rows, all], id) {
  return table({
    rows: rows.map((row) => ({ at: row.at, sides: sidesOf(row.between.map((account, i) => ({ account: named(all, account), gave: row.gave[i] })), id) })),
    more: 25, filter: id === undefined, none: 'No trade has finished yet.',
    columns: [
      id === undefined ? { title: 'Player', main: true, value: (row) => playerLink(row.sides[0].account) } : null,
      id === undefined ? { title: 'Gave', value: (row) => stacks(row.sides[0].gave) } : null,
      { title: id === undefined ? 'Other player' : 'With', main: id !== undefined, value: (row) => playerLink(row.sides[1].account) },
      id === undefined ? null : { title: 'They gave', value: (row) => stacks(row.sides[0].gave) },
      { title: id === undefined ? 'Gave in return' : 'They got', value: (row) => stacks(row.sides[1].gave) },
      { title: 'When', value: (row) => when(row.at) },
    ].filter(Boolean),
  });
}

function marketTable([listings, all]) {
  const order = Object.keys(LISTINGS);
  const takeDown = (listing) => {
    if (listing.state !== 'open') return null;
    const seller = nameOf(named(all, listing.seller));
    return quick({
      title: 'Take down a listing', label: 'Take it down', method: 'market.cancel', fixed: { listing: listing.id },
      confirm: { title: `Take down ${seller}'s listing?`, text: `${seller} gets the items and the listing fee back from the Marketplace.`, button: 'Take it down' },
      done: ({ told }) => (told ? 'Taken down. The seller sees it now.' : 'Taken down. The seller sees it at their next login.'), then: refresh,
    });
  };
  return table({
    rows: [...listings].sort((a, b) => order.indexOf(a.state) - order.indexOf(b.state) || new Date(a.ends) - new Date(b.ends)),
    filter: true, none: 'Nothing is for sale. What players put up in the Marketplace shows here.',
    columns: [
      { title: 'Items', main: true, value: (l) => stack(l.prefab, l.count) },
      { title: 'Seller', value: (l) => playerLink(named(all, l.seller)) },
      { title: 'Price in flux', end: true, value: (l) => number(l.price) },
      { title: 'State', value: (l) => (l.state === 'open' ? el('span', {}, 'For sale, ends ', when(l.ends)) : LISTINGS[l.state] || words(l.state)) },
      { title: 'Listed', value: (l) => when(l.listed) },
    ],
    buttons: can('market.cancel') ? takeDown : undefined,
  });
}

function tradesPage({ account }) {
  const id = account === undefined ? undefined : Number(account);
  const only = id === undefined ? {} : { account: id };
  const who = field({ name: 'account', type: 'account', label: 'Show', optional: true, placeholder: 'Every player', value: id });
  who.node.addEventListener('pick', (event) => go(`#/players/trades/${event.detail.value}`));
  who.node.addEventListener('input', (event) => { if (id !== undefined && !event.target.value) go('#/players/trades'); });
  const market = can('market.list');
  return areaPage(market ? 'Trades and market' : 'Trades', market ? 'What players swap at trading posts and sell to each other.' : 'What players swap at trading posts.', '#/players/trades',
    who.node,
    can('trade.list') ? section({ title: 'Trading now' }, load(() => Promise.all([read('trade.list'), people()]), (got) => tradesNow(got, id))) : null,
    market ? section({ title: 'Marketplace' }, load(() => readListings(only), marketTable)) : null,
    can('trade.history') ? section({ title: 'Finished trades' }, load(() => readTrades({ ...only, limit: 200 }), (got) => finishedTrades(got, id))) : null);
}

// ----- one player: what is known -----------------------------------------------------------

const RANKS = { 100: 'player', 400: 'staff', 1000: 'developer' };

// A player's rank and when it was given, from the audit log, since no method tells it: null when
// it was never changed, or when the profile that holds it was replaced after. A log that does not
// load is `failed`, and empties nothing else.
async function rankOf(p) {
  if (!can('audit.tail')) return null;
  const rows = await read('audit.tail', { n: 5000, action_prefix: 'account.' }).catch(() => null);
  if (!rows) return { failed: true };
  const last = rows.filter((row) => row.target === `account:${p.id}` && ['account.privilege', 'account.reset_profile', 'account.restore'].includes(row.action))
    .sort((a, b) => b.id - a.id)[0];
  if (!last || last.action !== 'account.privilege' || (p.imported_at && new Date(p.imported_at) > new Date(last.ts))) return null;
  const level = / to (\d+)$/.exec(last.note || '');
  const name = level && RANKS[level[1]];
  return name ? { name, at: last.ts } : null;
}

export const KINDS = {
  ban: { is: 'Banned', noun: 'Ban', lift: 'account.unban', undo: 'Lift the ban' },
  mute: { is: 'Muted', noun: 'Mute', lift: 'account.unmute', undo: 'Lift the mute' },
  trade: { is: 'Kept from trading', noun: 'Trade block', lift: 'account.trade_unblock', undo: 'Lift the trade block' },
  kick: { is: 'Kicked', noun: 'Kick' },
};
const CHANNELS = { say: 'say', world: 'world', global: 'global', club: 'club', whisper: 'whisper' };

function ends(sanction) {
  return sanction.ends_at ? ['ends ', when(sanction.ends_at)] : 'for good';
}

function glance(p, [record, all]) {
  const held = record.sanctions.filter((s) => s.in_force);
  const same = (test) => {
    const others = record.alts.filter(test).map((alt, i) => [i ? ', ' : '', playerLinkOf(all, alt.account)]);
    if (!record.address_days) return 'not known, addresses and PCs are not kept';
    return others.length ? el('span', {}, others) : 'nobody';
  };
  return facts([
    ['Last login', when(record.last_login)],
    ['In force against them', held.length ? lines(...held.map((s) => [`${KINDS[s.kind].is}, `, ends(s)])) : 'nothing'],
    ['Spam reports', record.reports_all ? `${number(record.reports_open)} open, ${number(record.reports_all)} in all` : 'none'],
    ['Notes', record.notes.length ? link(`#/players/${p.id}/moderation`, plural(record.notes.length, 'note')) : 'none'],
    p.on_network ? ['Same PC as', same((alt) => alt.pcs)] : null,
    ['Same address as', same((alt) => alt.shared)],
  ]);
}

function aboutThem([about, all]) {
  const top = about.classes.slice(0, 3).map((c) => `${progress.className(c.class)} ${c.level}`).join(', ');
  const more = about.classes.length - 3;
  return facts([
    ['Joined', when(about.joined)],
    ['Invited by', about.inviter ? playerLink(named(all, about.inviter)) : 'nobody, or not known'],
    ['Players they brought', number(about.invited)],
    ['Credits', number(about.credits)],
    ['Cubits', number(about.cubits)],
    ['Highest classes', top ? `${top}${more > 0 ? ` and ${number(more)} more` : ''}` : 'none yet'],
    ['Apps they let in', about.apps.length ? lines(...about.apps.map((app) => [`${app.name}, `, app.used_at ? ['last used ', when(app.used_at)] : 'not used yet'])) : 'none'],
    ['Launcher', about.launchers ? [`${plural(about.launchers, 'launcher')} signed in, last used `, when(about.launcher_used_at)] : 'not signed in'],
  ]);
}

function whereabouts([at, rooms]) {
  const world = rooms.find((w) => w.id === at.world);
  return facts([
    ['World', link(`#/worlds/${at.world}`, at.world_name)],
    ['Kind of world', world && kindOf(world)],
    ['Position', ['x', 'y', 'z'].map((axis, i) => `${axis} ${Math.round(at.position[i])}`).join(', ')],
    ['With them', `${plural(at.players - 1, 'other player')}, ${plural(at.mobs, 'creature')}`],
    ['Moved too fast', at.move_strikes ? plural(at.move_strikes, 'time') : 'never in this world'],
  ]);
}

export const SOURCES = { world: 'Play, or an admin', trade: 'A trade', market: 'The Marketplace', store: 'The store', claim: 'A claim', restore: 'A restored profile' };
export const REASONS = {
  'wallet.grant': 'An admin', 'store.purchase': 'Bought in the store', 'store.grant': 'An admin, from the store', 'store.item': 'An item used',
  'store.claim': 'A claim', market: 'The Marketplace', 'account.delete': 'The account was deleted', trade: 'A trade', 'account.restore': 'A profile was put back', 'account.reset_profile': 'A profile was emptied',
};

function signed(n) {
  return n > 0 ? `+${number(n)}` : number(n);
}

function itemMoves(p) {
  const holder = el('div');
  const show = (prefab) => holder.replaceChildren(load(() => read('economy.flow', { account: p.id, limit: 200, ...(prefab ? { item: prefab } : {}) }), (flow) => table({
    rows: flow.items, more: 8, compact: true, none: prefab ? 'None of it has come or gone.' : 'No item has come or gone yet.',
    columns: [
      { title: 'Item', main: true, value: (r) => itemName(r.prefab) },
      { title: 'Change', end: true, side: true, value: (r) => signed(r.delta) },
      { title: 'From', value: (r) => SOURCES[r.source] || words(r.source) },
      { title: 'When', value: (r) => when(r.at) },
    ],
  })));
  show();
  if (!can('item.search')) return holder;
  const pick = field({ name: 'item', type: 'item', label: 'Only this item', optional: true });
  let narrowed = false;
  pick.node.querySelector('.optional').remove();
  pick.node.addEventListener('pick', (event) => { narrowed = true; show(event.detail.prefab); });
  pick.node.addEventListener('input', (event) => { if (narrowed && !event.target.value) { narrowed = false; show(); } });
  return [pick.node, holder];
}

function moneyMoves(flow) {
  return table({
    rows: flow.wallet, more: 8, compact: true, none: 'No credits or cubits have come or gone yet.',
    columns: [
      { title: 'Currency', main: true, value: (r) => words(r.currency) },
      { title: 'Change', end: true, side: true, value: (r) => signed(r.delta) },
      { title: 'From', value: (r) => lines(REASONS[r.reason] || words(r.reason), r.product && words(r.product)) },
      { title: 'When', value: (r) => when(r.at) },
    ],
  });
}

function summary(p, record) {
  return [
    section({}, load(() => Promise.all([record(), people()]), (got) => glance(p, got))),
    can('account.about') ? section({ title: 'About them' }, load(() => Promise.all([read('account.about', { account: p.id }), people()]), aboutThem)) : null,
    p.session && p.session.world && can('player.where')
      ? section({ title: 'Where they are' }, load(() => Promise.all([read('player.where', { account: p.id }), worlds()]), whereabouts)) : null,
    can('economy.flow') ? columns(
      section({ title: 'Items that came and went', text: 'Newest first. What they pick up in a world shows once that world has saved.' }, itemMoves(p)),
      section({ title: 'Credits and cubits' }, load(() => read('economy.flow', { account: p.id, limit: 50 }), moneyMoves))) : null,
    can('trade.history') ? section({ title: 'Newest trades', actions: [link(`#/players/trades/${p.id}`, can('market.list') ? 'All their trades and listings' : 'All their trades')] },
      load(() => readTrades({ account: p.id, limit: 5 }), (got) => finishedTrades(got, p.id))) : null,
  ];
}

// ----- one player: moderation --------------------------------------------------------------

const SPANS = [['30', '30 minutes'], ['60', '1 hour'], ['1440', '1 day'], ['10080', '7 days'], ['43200', '30 days'], ['good', 'For good'], ['own', 'Another time, in minutes']];

function spanText(minutes) {
  if (minutes === undefined) return 'for good';
  const known = SPANS.find(([value]) => value === String(minutes));
  return `for ${known ? known[1] : plural(minutes, 'minute')}`;
}

// An action that lasts for a time: its fields, then the time, from a list or in minutes.
function timed(spec, usual) {
  let own = null;
  const node = action({
    ...spec,
    fields: [...spec.fields,
      { name: 'span', label: 'For how long', type: 'select', options: SPANS, value: usual, onchange: (value) => { own.hidden = value !== 'own'; } },
      { name: 'minutes', label: 'Minutes', type: 'int', min: 1, max: MINUTES_MAX, optional: true }],
    build: ({ span, minutes, ...rest }) => {
      if (span === 'good') return rest;
      if (span === 'own' && minutes === undefined) throw new Error('Type the number of minutes.');
      return { ...rest, minutes: span === 'own' ? minutes : Number(span) };
    },
  });
  if (!node) return null;
  own = node.querySelector('.field.int');
  own.querySelector('.optional').remove();
  own.hidden = true;
  return node;
}

function reason(placeholder) {
  return { name: 'reason', label: 'Why', recall: 'reason', options: WHY, placeholder, max: REASON_MAX, help: 'Kept in their history, for the admins and moderators only.' };
}

function toldField(where) {
  return { name: 'told', label: 'Reason they read', recall: 'told', options: WHY, max: REASON_MAX, optional: true, help: `Shown to them ${where}. Without one, they read that no reason was given.` };
}

function inForce(p, [history, denied]) {
  const rows = [];
  if (!p.allowed) rows.push(el('li', { class: 'bad' }, el('span', {}, 'Off the allow list, so they cannot log in')));
  if (p.waiting) rows.push(el('li', { class: 'wait' }, el('span', {}, 'Signed up, and cannot log in before someone approves it'), link('#/access', 'Review')));
  if (importHolds(p)) rows.push(el('li', { class: 'wait' }, el('span', {}, 'Cannot log in while their official profile is waited for'), can('import.status') ? link(`#/players/${p.id}/account`, 'Settle it') : null));
  for (const [kind, { is, lift, undo }] of Object.entries(KINDS)) {
    const held = history.sanctions.filter((s) => s.kind === kind && s.in_force);
    if (!held.length) continue;
    rows.push(el('li', {}, el('span', {}, lines(...held.map((s) => [el('strong', {}, is), s.channel ? ` in ${CHANNELS[s.channel] || s.channel} chat` : '', ', ', ends(s), `. ${sentence(s.reason)}`]))),
      quick({ title: undo, method: lift, fixed: { account: p.id }, done: () => `${undo.replace('Lift the', 'The')} on ${p.name} is lifted.`, then: refresh })));
  }
  const blocked = (denied || []).filter((ban) => ban.account && ban.account.id === p.id);
  if (!denied) rows.push(el('li', {}, el('span', {}, 'The blocked addresses did not load')));
  if (blocked.length) rows.push(el('li', {}, el('span', {}, el('strong', {}, 'Blocked'), ` from ${plural(blocked.length, 'address', 'addresses')} they logged in from`), link('#/access', 'Review')));
  if (history.reports_open) rows.push(el('li', {}, el('span', {}, `${plural(history.reports_open, 'spam report')} open against them`), link('#/players/reports', 'Read')));
  return rows.length ? el('ul', { class: 'rows' }, rows) : empty(`Nothing holds ${p.name} back.`);
}

export function author(text, all) {
  const [, kind, id] = /^(account|uid) (\d+)$/.exec(text) || [];
  if (kind === 'account') return playerLink(named(all, Number(id)));
  return kind === 'uid' ? `an admin (system user ${id})` : text.replace(/^admin /, '');
}

function notesTable([{ notes }, all]) {
  return table({
    rows: notes, more: 20, none: 'No one has written a note on them.',
    columns: [
      { title: 'Note', main: true, value: (n) => n.text },
      { title: 'By', value: (n) => author(n.author, all) },
      { title: 'When', value: (n) => when(n.created_at) },
    ],
  });
}

function historyTable(history) {
  const state = (s) => (s.in_force ? tagged('In force') : s.lifted_at ? el('span', {}, 'lifted ', when(s.lifted_at)) : 'over');
  return table({
    rows: history.sanctions, more: 20, none: 'They were never banned, muted, kept from trading or kicked.',
    columns: [
      { title: 'What', main: true, value: (s) => (s.channel ? `${KINDS[s.kind].noun}, ${CHANNELS[s.channel] || s.channel} chat` : KINDS[s.kind].noun) },
      { title: 'When', value: (s) => when(s.created_at) },
      { title: 'Until', value: (s) => (s.kind === 'kick' ? 'once' : when(s.ends_at, 'for good')) },
      { title: 'State', value: state },
      { title: 'Why', value: (s) => s.reason },
      { title: 'They read', value: (s) => s.told || null },
    ],
  });
}

function altsTable([{ alts, address_days: days }, all]) {
  if (!days) return empty('The server is set to keep no addresses, so it cannot tell.');
  return table({
    rows: alts, none: `No other account did in the last ${plural(days, 'day')}.`, open: (a) => `#/players/${a.account.id}/moderation`,
    columns: [
      { title: 'Player', main: true, value: (a) => nameOf(named(all, a.account)) },
      { title: 'Addresses shared', end: true, value: (a) => number(a.shared) },
      { title: 'Last seen there', value: (a) => when(a.last_seen) },
    ],
  });
}

function kickForm(p) {
  return {
    title: 'Kick', text: 'Puts them out of the game once. They may come back at once.', method: 'session.kick', fixed: { account: p.id }, danger: false,
    fields: [
      { name: 'to', label: 'Where to', type: 'select', options: [['off', 'Out of the game'], ['hub', 'Back to the hub']], value: 'off' },
      { name: 'line', label: 'What they read first', recall: 'kick', placeholder: 'You have been kicked from world', max: LINE_MAX, optional: true },
    ],
    confirm: ({ to }) => ({ title: to === 'hub' ? `Send ${p.name} to the hub?` : `Kick ${p.name}?`, text: 'They read the line in chat first.', button: to === 'hub' ? 'Send them' : 'Kick' }),
    done: settled(p, ({ to }) => (to === 'hub' ? `${p.name} is on the way to the hub.` : `${p.name} was kicked.`)), then: refresh,
  };
}

function moderation(p, record) {
  const history = once(() => read('account.sanctions', { account: p.id }));
  const fixed = { account: p.id };
  return [
    section({ title: 'In force now' }, load(() => Promise.all([history(), can('access.denied') ? read('access.denied', { all: false }).catch(() => null) : []]), (got) => inForce(p, got))),
    can('watch.show') ? section({ title: 'What the server saw', text: 'What their game did that a fair one does not. Lag causes some of it too.' },
      load(() => Promise.all([read('watch.show', { account: p.id, days: WATCH_DAYS }), people()]), (got) => watchPart(p, got))) : null,
    can('watch.links') ? el('p', {}, mapLink(p.id)) : null,
    actions(
      {
        title: 'Write a note', text: 'For the other admins and moderators. The player never sees it.', method: 'account.note', fixed, submit: 'Keep the note',
        fields: [{ name: 'text', label: 'Note', type: 'long', max: NOTE_MAX }], build: ({ text }) => ({ text: text.replace(/\s+/g, ' ') }), done: () => 'Note kept.', then: refresh,
      },
      timed({
        title: 'Mute', text: 'They still read chat but cannot write in it.', method: 'account.mute', fixed,
        fields: [reason('Spam in world chat'), { name: 'channel', label: 'Where', type: 'select', optional: true, placeholder: 'All chat', options: [['say', 'Say, to those near them'], ['world', 'World chat'], ['global', 'Global chat'], ['club', 'Club chat'], ['whisper', 'Whispers']] }],
        done: (r, { minutes }) => `${p.name} is muted ${spanText(minutes)}.`, then: refresh,
      }, '60'),
      p.session ? kickForm(p) : null,
      timed({
        title: 'Keep from trading', text: 'No trading posts and no Marketplace. A trade they are in ends.', method: 'account.trade_block', fixed, submit: 'Block trading',
        fields: [reason('Tried to cheat in a trade'), toldField('on the website')], done: (r, { minutes }) => `${p.name} is kept from trading ${spanText(minutes)}.`, then: refresh,
      }, '10080'),
      {
        title: 'Rename', text: 'Gives them another name.', method: 'account.rename', fixed,
        fields: [{ name: 'name', label: 'New name', max: NAME_MAX, help: '3 to 19 letters, digits or _, not taken by anyone else.' }],
        confirm: ({ name }) => ({ title: `Rename ${p.name} to ${name}?`, text: p.session ? 'They are logged off and come back under the new name.' : 'They have it at their next login.', button: 'Rename', danger: false }),
        done: settled(p, (r) => `${p.name} is now ${nameOf(r.account)}.`), then: refresh,
      },
      p.label ? {
        title: 'Have them choose a name', text: 'Frees their name. The game asks them for a new one at their next login.', method: 'account.rename', fixed: { ...fixed, next_login: true }, submit: 'Free their name',
        confirm: { title: `Free the name ${p.name}?`, text: p.session ? 'They are logged off, and anyone can take the name from now on.' : 'Anyone can take it from now on.', button: 'Free their name' },
        done: settled(p, () => `${p.name} chooses a new name at their next login.`), then: refresh,
      } : null),
    actions(
      timed({
        title: 'Ban', text: 'They leave the game at once and cannot log in.', method: 'account.ban', fixed, fields: [reason('Kept insulting others'), toldField('in the launcher and on the website, where they can send one appeal')],
        confirm: ({ minutes }) => ({ title: `Ban ${p.name} ${spanText(minutes)}?`, text: `They leave the game at once and cannot log in ${minutes === undefined ? 'until someone lifts the ban' : 'until it ends'}.`, button: 'Ban' }),
        done: settled(p, (r, { minutes }) => `${p.name} is banned ${spanText(minutes)}.`), then: refresh,
      }, '10080'),
      timed({
        title: 'Block their addresses', text: 'Refuses every connection from the internet addresses they logged in from.', method: 'access.deny', fixed, submit: 'Block them',
        fields: [reason('Came back on a new account')],
        confirm: ({ minutes }) => ({ title: `Block the addresses of ${p.name} ${spanText(minutes)}?`, text: 'Everyone who plays from the same address is logged off and kept out too, such as others in the same home.', button: 'Block them' }),
        done: settled(p, ({ bans, ended }) => (bans.length ? `Blocked ${plural(bans.length, 'address', 'addresses')}, logged off ${plural(ended, 'player')}.` : 'No address of theirs is kept, so nothing was blocked.')), then: refresh,
      }, '43200')),
    section({ title: 'Notes' }, load(() => Promise.all([record(), people()]), notesTable)),
    section({ title: 'History' }, load(history, historyTable)),
    section({ title: 'Others from the same address', text: 'Other accounts that logged in from an internet address they used. It may be one person, or people in one home.' }, load(() => Promise.all([record(), people()]), altsTable)),
  ];
}

// ----- one player: logins ------------------------------------------------------------------

function logins(p) {
  const fixed = { account: p.id };
  const has = p.login && !signingUp(p);
  return [
    section({
      title: 'Where they are logged in', text: 'Each login that still works, and the internet address it was made from.',
      actions: [quick({
        title: 'End every login', label: 'End all of them', method: 'auth.revoke', fixed,
        confirm: { title: `End every login of ${p.name}?`, text: 'They are logged off now and type their password again to come back.', button: 'End them' },
        done: settled(p, (r) => `Ended ${plural(r.tickets, 'login')}.`), then: refresh,
      })],
    }, load(() => read('auth.sessions', fixed), (rows) => table({
      rows, none: 'No login of theirs works now. One shows here after they type their password in the game.',
      columns: [
        { title: 'Address', main: true, value: (t) => t.address || 'Any address' },
        { title: 'Made', value: (t) => when(t.issued_at) },
        { title: 'First used', value: (t) => when(t.first_used_at, 'not yet') },
        { title: 'Ends', value: (t) => when(t.expires_at) },
      ],
    }))),
    actions(
      {
        title: has ? 'Make a reset code' : 'Make a setup code', method: 'account.setup_code', fixed,
        text: has ? 'Lets them set a new password when they forgot theirs.' : 'Lets them choose a login name and password for this account, and keep all they have.',
        fields: [{ name: 'days', label: 'Days it works', type: 'int', value: has ? 1 : 7, min: 1, max: CODE_DAYS_MAX, optional: true, help: 'Empty for no end.' }],
        done: (made) => [
          el('p', {}, `For ${p.name}. It works once${made.expires_at ? ' and ends ' : ' and has no end'}`, made.expires_at ? when(made.expires_at) : '', '.'),
          secret(made.code),
          el('p', {}, `In the game's login window they type ${has ? 'their login name' : 'a login name'} and a new password, then this code in the box that opens.`),
        ],
      },
      {
        title: 'Make a test login', text: 'A ticket that logs a test copy of the game in as them, without their password.', method: 'auth.ticket', fixed, submit: 'Make it',
        done: (made) => [
          el('p', {}, `Logs in as ${p.name}. It ends `, when(made.expires_at), '.'),
          secret(made.ticket, 'Keep it like a password. It is not shown again.'),
          el('button', { type: 'button', class: 'quiet', onclick: () => saveFile(`ticket-${p.id}.txt`, 'text/plain', made.ticket) }, 'Save as a file'),
        ],
      }),
  ];
}

// ----- one player: account -----------------------------------------------------------------

// trvd refuses the login of an account whose import is `never` or `armed`: it has no way to the
// official servers.
const IMPORTS = {
  never: 'They cannot log in. Their first login has to read their official profile, and this version of the server cannot do that.',
  armed: 'They cannot log in. Their next login has to read their official profile, and this version of the server cannot do that.',
  staged: 'Read from the official servers, and waiting for you to apply it.',
};
const PROFILE_PARTS = { characters: 'Classes', inventory: 'Items', collections: 'Collections', profile_meta: 'Other progress', cornerstones: 'Cornerstones' };

function changes(p, report, params) {
  const none = report.tables.every((t) => !t.added && !t.replaced) && !report.cornerstone_revision;
  return [
    el('p', {}, none ? 'Nothing they have here would change.' : 'This is what would change. Nothing has changed yet.'),
    table({
      rows: report.tables, none: 'Nothing was read from the official servers.',
      columns: [
        { title: 'What', main: true, value: (t) => PROFILE_PARTS[t.table] || words(t.table) },
        { title: 'Added', end: true, value: (t) => number(t.added) },
        { title: 'Replaced', end: true, value: (t) => number(t.replaced) },
        { title: 'Kept as here', end: true, value: (t) => number(t.kept_local) },
        { title: 'The same', end: true, value: (t) => number(t.unchanged) },
      ],
    }),
    quick({
      title: 'Apply the import', label: 'Apply it', kind: 'danger', method: 'import.apply', fixed: { ...params, dry_run: false },
      confirm: { title: `Apply the import to ${p.name}?`, text: 'What they have here changes as listed. A copy of it is kept first, so you can go back.', button: 'Apply it' },
      done: () => `The import of ${p.name} is applied.`, then: refresh,
    }),
  ];
}

function importPart(p, { state, ...status }) {
  const fixed = { account: p.id };
  const staged = Object.entries(status.staged_rows).map(([part, n]) => `${PROFILE_PARTS[part] || words(part)}: ${number(n)}`);
  return spaced(
    el('p', {}, state !== 'imported' ? IMPORTS[state] || words(state) : status.imported_from_build ? 'Brought over. They play with the copy held here.' : 'Nothing is on record as brought over. They play with what they have here.'),
    status.imported_from_build || staged.length ? facts([
      ['Last brought over', status.imported_from_build ? when(status.imported_at) : undefined],
      ['From game version', status.imported_from_build],
      ['Waiting to be applied', staged.length ? lines(...staged) : undefined],
    ]) : null,
    actions(
      state === 'imported' ? {
        title: 'Read it at their next login', text: 'Keeps them out until it is called off, as this version of the server cannot read official profiles.', method: 'import.arm', fixed, submit: 'Wait for it', danger: true,
        confirm: { title: `Keep ${p.name} out until this is called off?`, text: 'Their next login has to read their official profile, and this version of the server cannot do that. Call it off here to let them in again.', button: 'Wait for it' },
        done: () => `${p.name} cannot log in until this is called off.`, then: refresh,
      } : null,
      state === 'staged' ? {
        title: 'Apply it', text: 'Shows what would change first.', method: 'import.apply', fixed: { ...fixed, dry_run: true }, submit: 'Show what would change', danger: false,
        fields: [
          { name: 'keep', label: 'When both sides have something', type: 'choice', value: 'merge', options: [
            ['merge', 'Keep what they did here', 'Only what was not changed on this server is replaced.'],
            ['remote_wins', 'Take the official one', 'It replaces what they have here, but their Cornerstone stays.'],
            ['cornerstone', 'Take the official one, Cornerstone too', 'What they built on their house plot here is replaced as well.']] },
        ],
        build: ({ keep }) => ({ mode: keep === 'merge' ? 'merge' : 'remote_wins', include_cornerstone: keep === 'cornerstone' }),
        done: (report, params) => changes(p, report, params),
      } : null,
      state === 'armed' ? { title: 'Call it off', text: 'They can log in again and keep what they have here.', method: 'import.cancel', fixed, done: () => `${p.name} can log in again.`, then: refresh } : null,
      state === 'staged' ? {
        title: 'Throw away what was read', text: 'They keep what they have here.', method: 'import.cancel', fixed, submit: 'Throw it away', danger: true,
        confirm: { title: `Throw away what was read for ${p.name}?`, text: 'They keep what they have here. This version of the server cannot read it again.', button: 'Throw it away' },
        done: () => 'Thrown away.', then: refresh,
      } : null,
      state === 'never' ? {
        title: 'Let them in without it', text: 'They can log in, and begin here with nothing from the official servers.', method: 'import.skip', fixed, danger: false,
        confirm: { title: `Let ${p.name} in without their official profile?`, text: 'They can log in from now on, and begin here with nothing from the official servers.', button: 'Let them in', danger: false },
        done: () => `${p.name} can log in now.`, then: refresh,
      } : null));
}

function why(text) {
  if (text.startsWith('before account.restore')) return 'Before another copy was put back';
  return { 'before account.reset_profile': 'Before a reset', 'before import.apply': 'Before an import', 'before import.apply_first': 'Before the first import' }[text] || words(text);
}

function snapshots(p, rows) {
  const restore = (s) => quick({
    title: 'Put a copy back', label: 'Put it back', method: 'account.restore', fixed: { account: p.id, snapshot: s.id },
    confirm: { title: `Put this copy of ${p.name}'s profile back?`, text: `It was taken ${when(s.taken_at).textContent}. What they have now is kept as another copy first.`, button: 'Put it back' },
    done: () => 'The copy is back.', then: refresh,
  });
  return spaced(
    p.session && rows.length ? el('p', { class: 'aside' }, 'They must be out before a copy can be put back.') : null,
    table({
      rows: [...rows].sort((a, b) => b.id - a.id), more: 10, none: 'No copy yet. One is taken before each import, reset and restore.',
      columns: [
        { title: 'Taken', main: true, value: (s) => when(s.taken_at) },
        { title: 'Why', value: (s) => why(s.reason) },
        { title: 'Size', end: true, value: (s) => bytes(s.bytes), raw: (s) => s.bytes, unit: 'bytes' },
      ],
      buttons: p.session || !can('account.restore') ? undefined : restore,
    }));
}

// The export itself stays out of the activity list, which shows only that it was made.
function exportButton(p) {
  const params = { account: p.id };
  const out = el('div');
  const button = el('button', { type: 'button', class: 'quiet', onclick: async () => {
    button.disabled = true;
    const reply = await api('account.export', params, { quiet: true });
    button.disabled = false;
    activity.unshift({ at: new Date(), method: 'account.export', params, reply: reply.ok ? { ok: true, result: 'Saved as a file.' } : reply });
    document.dispatchEvent(new Event('activity'));
    out.replaceChildren(...(reply.ok ? [] : [notice('refused', sentence(reply.error.message))]));
    if (!reply.ok) return;
    saveFile(`account-${p.id}.json`, 'application/json', JSON.stringify(reply.result, null, 2));
    toast('Saved as a file.');
  } }, 'Download it');
  return [el('div', {}, button), out];
}

const RANK_CHOICES = [
  ['player', 'Player', 'Plays as everyone does.'],
  ['staff', 'Staff', 'Comes in while logins are locked, and opens community chests.'],
  ['developer', 'Developer', 'Staff, with the extra /club commands of the game.'],
];

function account(p) {
  const fixed = { account: p.id };
  const rank = once(() => rankOf(p));
  const email = once(async () => (can('account.email') ? read('account.email', fixed).catch(() => null) : undefined));
  const shown = (got, value) => (got === undefined ? null : got ? value(got) : 'did not load');
  const { session } = p;
  return [
    section({}, load(() => Promise.all([rank(), email()]), ([known, address]) => facts([
      ['Account number', String(p.id)],
      ['Login name', loginName(p) || 'none yet'],
      ['Email address', shown(address, (r) => r.email || 'none')],
      ['2FA', shown(address, (r) => ({ app: 'on, with an authenticator app', email: 'on, with codes by mail' })[r.two_factor] || 'off')],
      ['Glyph account, partly hidden', p.masked_glyph_id],
      ['On the allow list', p.allowed ? 'yes' : 'no'],
      ['Rank', !known ? 'no change on record' : known.failed ? 'did not load' : [words(known.name), ', set ', when(known.at)]],
    ]))),
    load(rank, (known) => actions(
      {
        title: 'Rank', text: 'What they may do beside playing.', method: 'account.privilege', fixed, submit: 'Set the rank',
        fields: [{ name: 'level', label: 'Rank', type: 'choice', options: RANK_CHOICES, value: known ? known.name : undefined }],
        confirm: ({ level }) => (level === 'developer' ? { title: `Make ${p.name} a developer?`, text: 'They get all that staff can do, and the extra /club commands of the game.', button: 'Make them a developer' } : null),
        done: (r) => `${p.name} is now ${RANKS[r.privilege] || `of rank ${r.privilege}`}.`, then: refresh,
      },
      {
        title: 'Where they log in to', text: 'Sends their next logins to a world of your choice, until the server restarts.', method: 'world.assign', fixed, submit: 'Set it',
        fields: [{ name: 'world', type: 'world', label: 'World', optional: true, placeholder: 'The hub, as usual', help: 'The server does not tell which one is set now.' }],
        done: (r) => `${p.name} logs in to ${r.world ? r.world.name : 'the hub'} from now on.`,
      },
      session ? {
        title: 'Run a chat command as them', text: 'Runs one of the server\'s ! commands as if they had typed it in chat.', method: 'player.command', fixed, submit: 'Run it',
        fields: [{ name: 'line', label: 'Command', names: 'command', recall: 'command', placeholder: '!where', max: LINE_MAX, help: '!help lists them all.' }],
        build: ({ line }) => ({ line: line.startsWith('!') ? line : `!${line}` }), done: (r) => r.reply,
      } : null), { lines: 2 }),
    can('account.two_factor_off') ? load(email, (r) => (r?.two_factor ? actions({
      title: 'Turn off their 2FA', text: 'For a player who lost their authenticator app or mail and has no recovery codes left.', method: 'account.two_factor_off', fixed, submit: 'Turn it off',
      confirm: { title: `Turn off the 2FA of ${p.name}?`, text: 'Their password alone signs them in then. Make sure that it is really them who asks. They can turn it on again on their account page.', button: 'Turn it off' },
      done: () => `${p.name} signs in with the password alone now.`, then: refresh,
    }) : null)) : null,
    can('mail.send') ? load(email, (r) => (r?.email ? section({ title: 'Write a mail', text: 'It goes to their confirmed address, at most 5 in a day.' }, writeMail(p)) : null)) : null,
    can('account.name_style') ? nameStyle(p) : null,
    can('account.snapshots') ? section({ title: 'Copies of their profile', text: 'Taken before something replaced it, so that you can go back.' }, load(() => read('account.snapshots', fixed), (rows) => snapshots(p, rows))) : null,
    can('import.status') ? section({ title: 'Official profile', text: 'What they had on the official servers, brought over to this one.' }, load(() => read('import.status', fixed), (status) => importPart(p, status))) : null,
    can('account.export') ? section({ title: 'Everything held about them', text: 'One file with all the server keeps of this account but its password, for when they ask for their data.' }, exportButton(p)) : null,
    p.allowed ? actions({
      title: 'Take off the allow list', text: 'They cannot log in any more. A ban does the same and is easier to undo.', method: 'account.deny', fixed, submit: 'Take off the list',
      confirm: { title: `Take ${p.name} off the allow list?`, text: 'They leave the game at once and cannot log in. Letting them back takes their full Glyph account id.', button: 'Take off the list' },
      done: settled(p, () => `${p.name} is off the allow list.`), then: refresh,
    }) : null,
    can('account.reset_profile') || can('account.delete') ? section({ title: 'Start over or erase', text: session ? 'Resetting their profile and deleting the account show here once they are out.' : null }, session ? null : actions(
      {
        title: 'Reset the profile', text: 'Takes away their classes, items and collections, and they begin anew.', method: 'account.reset_profile', fixed, submit: 'Reset it',
        confirm: { title: `Reset the profile of ${p.name}?`, text: 'Their classes, items and collections go, and their next login begins anew. A copy is kept, so you can put it back.', button: 'Reset it' },
        done: () => `The profile of ${p.name} is reset.`, then: refresh,
      },
      {
        title: 'Delete the account', text: 'Erases them for good: profile, items, logins and name.', method: 'account.delete', fixed, submit: 'Delete it',
        confirm: { title: `Delete ${p.name} for good?`, text: 'Their profile and every copy of it, their items, logins and name are erased. Only the records of money, trades and clubs stay, without a name.', button: 'Delete for good', type: p.name },
        done: () => 'Deleted.', then: () => { toast(`${p.name} is deleted.`); go('#/players'); },
      })) : null,
  ];
}

// ----- one player: the page ----------------------------------------------------------------

const SECTIONS = [
  { key: '', label: 'Summary', needs: [], draw: summary },
  { key: 'moderation', label: 'Moderation', needs: ['account.sanctions'], draw: moderation },
  { key: 'timeline', label: 'Timeline', needs: ['account.timeline'], draw: timeline },
  { key: 'items', label: 'Items', needs: ['inventory.list'], draw: (p) => items.itemsSection(p) },
  { key: 'progress', label: 'Progress', needs: ['progression.show'], draw: (p) => progress.progressSection(p) },
  { key: 'logins', label: 'Logins', needs: ['auth.sessions'], draw: logins },
  { key: 'account', label: 'Account', needs: ['account.privilege', 'account.snapshots', 'account.export', 'account.delete'], draw: account },
];

// The last known header of each player, so that going from tab to tab does not blank it.
const seen = new Map();

async function standing(p, record) {
  const [{ sanctions }, rank] = await Promise.all([record(), rankOf(p)]);
  const held = [...new Set(sanctions.filter((s) => s.in_force).map((s) => s.kind))];
  return [
    ...held.map((kind) => [KINDS[kind].is, kind === 'ban' ? 'bad' : 'quiet']),
    ...(rank && rank.failed ? [['Rank did not load', 'quiet']] : rank && rank.name !== 'player' ? [[words(rank.name), 'quiet']] : []),
  ];
}

function playerPage({ id, section: part = '' }) {
  const lead = el('span');
  const buttons = el('span', { class: 'title-actions' });
  const panel = el('div', { hidden: true });
  const chosen = SECTIONS.find((s) => s.key === part);
  const served = (s) => !s.needs.length || s.needs.some(can);
  const held = seen.get(Number(id));

  const head = (p, tags) => {
    const { session } = p;
    view.querySelector('h1').textContent = p.name;
    lead.replaceChildren(...[
      session ? tag(session.world ? `In ${session.world}` : 'On the way in', 'in') : tag('Out'),
      p.allowed ? null : tag('Denied', 'bad'),
      signingUp(p) ? tag('Signing up') : p.waiting ? tag('Waiting for approval') : null,
      importHolds(p) ? tag('Waiting for an import') : null,
      p.waiting === null ? tag('Approval did not load') : null,
      ...tags.map(([text, tone]) => tag(text, tone)),
      session ? `In for ${since(session)}.` : null,
      `Account ${p.id}${p.label ? '' : ', no name yet'}${loginName(p) ? `, login name ${loginName(p)}` : ''}${p.on_network ? ', played with a Network account' : ''}.`,
      p.others && p.others.length ? el('span', {}, 'Same player: ', p.others.map((one, i) => [i ? ', ' : '', link(`#/players/${one.id}`, one.name)]), '. ', link(`#/players/of/${p.first_character}`, 'All their characters')) : null,
    ].filter(Boolean).flatMap((piece) => [piece, ' ']));
    const move = session && can('world.tp') ? el('button', { type: 'button', class: 'quiet', 'aria-expanded': String(!panel.hidden), onclick: () => {
      panel.hidden = !panel.hidden;
      move.setAttribute('aria-expanded', String(!panel.hidden));
      if (!panel.hidden && panel.querySelector('input')) panel.querySelector('input').focus();
    } }, 'Move to a world') : null;
    buttons.replaceChildren(...[
      move,
      session ? quick({
        title: 'Kick', kind: 'quiet apart', method: 'session.kick', fixed: { account: p.id },
        confirm: { title: `Kick ${p.name}?`, text: 'They read that they were kicked and leave the game. They may come back at once.', button: 'Kick' },
        done: settled(p, () => `${p.name} was kicked.`), then: refresh,
      }) : null,
    ].filter(Boolean));
  };

  const get = async () => {
    const all = await everyone();
    const p = all.find((one) => one.id === Number(id));
    if (!p) return null;
    p.others = p.first_character ? all.filter((one) => one.first_character === p.first_character && one.id !== p.id) : [];
    if (view.isConnected) document.title = `${p.name}, New Dawn admin`;
    head(p, held ? held.tags : []);
    return p;
  };
  const draw = (p) => {
    if (!p) {
      view.querySelector('h1').textContent = 'No such player';
      view.querySelector('.tabs').remove();
      return empty(`No player has the number ${id}.`, link('#/players', 'See everyone'));
    }
    const record = once(() => read('account.record', { account: p.id }));
    standing(p, record).then((tags) => { seen.set(p.id, { p, tags }); head(p, tags); }, () => head(p, [['Bans and mutes did not load', 'quiet']]));
    const move = p.session ? form({
      title: 'Move to a world', method: 'world.tp', fixed: { account: p.id }, submit: 'Move them',
      fields: [{ name: 'world', type: 'world', label: 'World' }, { name: 'position', type: 'vec3', label: 'Where in it', optional: true, help: 'Empty for where everyone arrives.' }],
      done: settled(p, (r) => `${p.name} is on the way to ${r.world.name}.`), then: refresh,
    }) : null;
    if (move) panel.replaceChildren(section({ title: `Move ${p.name} to a world` }, move));
    return el('div', { class: 'page' }, chosen.draw(p, record));
  };

  const view = page({
    title: held ? held.p.name : 'Player', lead, actions: [buttons], back: { href: '#/players', label: 'Players' },
    tabs: SECTIONS.filter(served).map((s) => ({ href: `#/players/${id}${s.key ? `/${s.key}` : ''}`, label: s.label, current: s.key === part })),
  }, panel, chosen && served(chosen) ? null : empty('There is nothing here for you to see or do.', link(`#/players/${id}`, 'Back to the summary')));
  if (held) head(held.p, held.tags);
  if (chosen && served(chosen)) view.append(load(get, draw, { lines: 5 }));
  showTab(view);
  return view;
}

// ----- addresses, and what the search box finds --------------------------------------------

export const routes = {
  players: listPage,
  'players/to/:section': listPage,
  'players/of/:id': accountPage,
  'players/held': heldPage,
  'players/reports/:show?': inboxPage,
  'players/bugs/:show?': bugsPage,
  'players/watch/:show?': watchPage,
  'players/links/:account?': linksPage,
  'players/trades/:account?': tradesPage,
  'players/:id/:section?': playerPage,
};

const MODERATION = { href: '#/players/to/moderation', where: 'a player\'s page, Moderation' };
const LOGINS = { href: '#/players/to/logins', where: 'a player\'s page, Logins' };
const ACCOUNT = { href: '#/players/to/account', where: 'a player\'s page, Account' };
const TIMELINE = { href: '#/players/to/timeline', where: 'a player\'s page, Timeline' };
const SUMMARY = { href: '#/players', where: 'a player\'s page' };

export const places = [
  ...items.places, ...progress.places,
  { title: 'Everyone', words: 'players accounts list who is in online offline', href: '#/players', method: 'account.list' },
  { title: 'Bans and mutes in force', words: 'banned muted trade block sanctions unban unmute lift end', href: '#/players/held', method: 'sanctions.list' },
  { title: 'Inbox', words: 'appeals appeal ban unban reply messages', href: '#/players/reports', method: 'appeals.list' },
  { title: 'Reply to an appeal', words: 'answer unban lift ready-made', href: '#/players/reports', method: 'appeals.answer' },
  { title: 'Spam reports', words: 'chat reported open resolved', href: '#/players/reports', method: 'reports.list' },
  { title: 'Resolve a spam report', words: 'close outcome', href: '#/players/reports', method: 'reports.resolve' },
  { title: 'Bug reports', words: 'launcher problem crash log error fixed answer', href: '#/players/bugs', method: 'bugs.list' },
  { title: 'Links between players', words: 'alts second accounts shared address invites map graph network', href: '#/players/links', method: 'watch.links' },
  { title: 'Watch', words: 'cheat cheating hack hacker speed teleport suspicious signals', href: '#/players/watch', method: 'watch.list' },
  { title: 'Largest gains from play', words: 'farm bot dupe items suspicious economy', href: '#/players/watch', method: 'watch.gains' },
  { title: 'What the server saw of a player', words: 'cheat hack signals evidence', method: 'watch.show', ...MODERATION },
  { title: 'Review what was seen of a player', words: 'cheat harmless lag verdict', method: 'watch.review', ...MODERATION },
  { title: 'Trades happening now', words: 'trading post swap running', href: '#/players/trades', method: 'trade.list' },
  { title: 'Finished trades', words: 'trading log swap history scam', href: '#/players/trades', method: 'trade.history' },
  { title: 'Marketplace listings', words: 'market sale auction selling price', href: '#/players/trades', method: 'market.list' },
  { title: 'Take down a listing', words: 'cancel market sale remove', href: '#/players/trades', method: 'market.cancel' },
  { title: 'Free unused names', words: 'reclaim inactive old accounts', href: '#/players', method: 'account.reclaim_names' },
  { title: 'Kick a player', words: 'disconnect log off throw out hub', method: 'session.kick', ...MODERATION },
  { title: 'Move a player to a world', words: 'teleport tp send bring', method: 'world.tp', ...SUMMARY },
  { title: 'Where a player is', words: 'position location coordinates find', method: 'player.where', ...SUMMARY },
  { title: 'Items and money that came and went', words: 'economy flow ledger credits cubits lost log', method: 'economy.flow', ...SUMMARY },
  { title: 'What is known of a player', words: 'record alts same address last login', method: 'account.record', ...SUMMARY },
  { title: 'All that happened to a player', words: 'timeline history events notes reports trades everything by time', method: 'account.timeline', ...TIMELINE },
  { title: 'Sign-ins of a player', words: 'timeline login address device password security history', method: 'account.sign_ins', ...TIMELINE },
  { title: 'Ban a player', words: 'block suspend keep out', method: 'account.ban', ...MODERATION },
  { title: 'Bans and mutes of a player', words: 'history sanctions in force', method: 'account.sanctions', ...MODERATION },
  { title: 'Write a note on a player', words: 'comment remark warn', method: 'account.note', ...MODERATION },
  { title: 'Lift a ban', words: 'unban pardon', method: 'account.unban', ...MODERATION },
  { title: 'Mute a player', words: 'silence chat', method: 'account.mute', ...MODERATION },
  { title: 'Lift a mute', words: 'unmute chat', method: 'account.unmute', ...MODERATION },
  { title: 'Keep a player from trading', words: 'trade block market', method: 'account.trade_block', ...MODERATION },
  { title: 'Lift a trade block', words: 'unblock trading', method: 'account.trade_unblock', ...MODERATION },
  { title: 'Block a player\'s addresses', words: 'ip ban deny network', method: 'access.deny', ...MODERATION },
  { title: 'Rename a player', words: 'name change', method: 'account.rename', ...MODERATION },
  { title: 'See a player\'s logins', words: 'tickets sessions addresses ip', method: 'auth.sessions', ...LOGINS },
  { title: 'End a player\'s logins', words: 'revoke tickets log out everywhere stolen', method: 'auth.revoke', ...LOGINS },
  { title: 'Reset a password', words: 'setup code forgot login', method: 'account.setup_code', ...LOGINS },
  { title: 'Make a test login', words: 'ticket token', method: 'auth.ticket', ...LOGINS },
  { title: 'Set a player\'s rank', words: 'staff developer privilege moderator promote', method: 'account.privilege', ...ACCOUNT },
  { title: 'Style a player\'s name', words: 'name color gradient rainbow effect css html', method: 'account.name_style_set', ...ACCOUNT },
  { title: 'Choose where a player logs in to', words: 'assign world spawn next login', method: 'world.assign', ...ACCOUNT },
  { title: 'Run a chat command as a player', words: 'exclamation !where !help', method: 'player.command', ...ACCOUNT },
  { title: 'Copies of a profile', words: 'snapshots backups', method: 'account.snapshots', ...ACCOUNT },
  { title: 'Put back a copy of a profile', words: 'snapshot restore undo backup', method: 'account.restore', ...ACCOUNT },
  { title: 'A player\'s official profile', words: 'import official trove bring over', method: 'import.status', ...ACCOUNT },
  { title: 'Read an official profile again', words: 'import arm', method: 'import.arm', ...ACCOUNT },
  { title: 'Apply an import', words: 'merge staged profile', method: 'import.apply', ...ACCOUNT },
  { title: 'Call off an import', words: 'cancel discard staged', method: 'import.cancel', ...ACCOUNT },
  { title: 'Skip an import', words: 'let in without official profile cannot log in', method: 'import.skip', ...ACCOUNT },
  { title: 'Download a player\'s data', words: 'export gdpr file everything', method: 'account.export', ...ACCOUNT },
  { title: 'Take a player off the allow list', words: 'deny disallow', method: 'account.deny', ...ACCOUNT },
  { title: 'Reset a player\'s profile', words: 'wipe start over', method: 'account.reset_profile', ...ACCOUNT },
  { title: 'Delete an account', words: 'erase remove gdpr', method: 'account.delete', ...ACCOUNT },
];
