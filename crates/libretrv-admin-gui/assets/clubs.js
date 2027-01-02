// Clubs: the live ones with their members and ranks, and the disbanded ones the server keeps.
import {
  actions, can, duration, el, empty, facts, go, link, load, number, page, people, playerLink, plural, read, refresh, section, table, tag, toast, when, worlds,
} from './ui.js';
import { ask, itemName, itemNode, live, nameItems } from './give.js';

const kind = (club) => (club.vault ? 'Vault club' : 'Club with a world');

// The worlds by id, for results that name them by a bare id.
async function worldNames() {
  const byId = new Map((can('world.list') ? await worlds().catch(() => []) : []).map((w) => [w.id, w]));
  return (id) => (byId.has(id) ? link(`#/worlds/${id}`, byId.get(id).name) : `world ${id}`);
}

// ----- all of them -------------------------------------------------------------------------

function liveClubs({ clubs, world }) {
  return table({
    rows: clubs, filter: true, none: 'No clubs yet. Players start them in the game, and they show up here.',
    open: (c) => `#/clubs/${c.id}`,
    columns: [
      { title: 'Club', main: true, value: (c) => c.name },
      { title: 'Kind', value: kind },
      { title: 'Members', end: true, value: (c) => number(c.members) },
      { title: 'Invited', end: true, value: (c) => number(c.invites) },
      { title: 'World', value: (c) => world(c.world) },
    ],
  });
}

const slots = (n) => (n ? plural(n, 'full slot') : 'nothing');

function disbanded({ clubs, world }) {
  const named = (id) => clubs.find((c) => c.id === id).name;
  const pick = { name: 'club', type: 'select', label: 'Club', options: clubs.map((c) => [String(c.id), `${c.name}, disbanded ${duration((Date.now() - new Date(c.disbanded_at)) / 1000)} ago`]) };
  return el('div', { class: 'described' },
    table({
      rows: clubs, filter: true, none: 'No disbanded clubs. When a club disbands, it is kept here with its world and chests.',
      columns: [
        { title: 'Club', main: true, value: (c) => c.name },
        { title: 'Kind', value: kind },
        { title: 'Disbanded', value: (c) => when(c.disbanded_at) },
        { title: 'In its chests', value: (c) => slots(c.chest_slots) },
        { title: 'In placed chests', value: (c) => slots(c.placed_slots) },
        { title: 'World', value: (c) => world(c.world) },
      ],
    }),
    clubs.length ? actions({
      title: 'Restore a club', text: 'Brings it back under a new master, with its world, chests and name as they were.', method: 'club.restore', submit: 'Restore',
      fields: [pick, { name: 'master', type: 'account', label: 'New master', help: 'The one who runs it. The game calls them its President.' }],
      build: ({ club, master }) => ({ club: Number(club), master }),
      done: (club) => `${club.name} is back.`, then: refresh,
    }) : null,
    clubs.length ? actions({
      title: 'Purge a club', text: 'Deletes it and its world for good. The server refuses while a chest of it holds something.', method: 'club.purge', submit: 'Purge',
      fields: [pick],
      build: ({ club }) => ({ club: Number(club) }),
      confirm: ({ club }) => ({ title: `Delete ${named(club)} for good?`, text: 'The club, its world and all that players built there are gone. Nothing brings them back.', button: 'Purge', type: named(club) }),
      done: (gone) => `Purged, with ${plural(gone.edits, 'changed block')} and ${plural(gone.objects, 'placed object')}.`, then: refresh,
    }) : null);
}

function clubs() {
  const get = (method) => async () => ({ clubs: await read(method), world: await worldNames() });
  return page({ title: 'Clubs', lead: 'Groups that players start in the game, each with its own world and chests.' },
    section({}, load(get('club.list'), liveClubs)),
    can('club.detached') ? section({ title: 'Disbanded clubs', text: 'Kept until you bring them back or delete them for good.' }, load(get('club.detached'), disbanded)) : null);
}

// ----- one club ----------------------------------------------------------------------------

// The ranks by number, and what the game shows for three of them.
const RANKS = ['Not a member', 'Invited', 'Initiate', 'Member', 'Captain', 'Manager', 'Officer', 'Leader', 'Master'];
const SHOWN = { 5: 'Enforcer', 7: 'VP', 8: 'President' };
const INVITED = 1;

// What each permission lets a rank do, by its number, in the order they are told. 1, 20, 22 and
// 24 do nothing any more.
const MAY = new Map([
  [0, 'build in the club world'], [13, 'build in basic zones'], [14, 'build in expert zones'], [27, 'garden'], [5, 'craft at its workbenches'], [4, 'shape the ground'],
  [3, 'use bombs'], [25, 'read club chat'], [2, 'speak in club chat'], [15, 'write its message of the day'], [10, 'use the club chest'], [11, 'use the officer chest'],
  [17, 'use fixtures'], [18, 'place and remove fixtures'], [19, 'buy and upgrade fixtures'], [21, 'control its characters'], [12, 'close off zones'], [6, 'invite players'],
  [7, 'promote'], [8, 'demote'], [9, 'kick'], [23, 'block players'], [16, 'change what the ranks may do'], [26, 'take over when the master stays away'],
]);
const RETIRED = [1, 20, 22, 24];

function allowed(ids) {
  return [...[...MAY].filter(([id]) => ids.includes(id)).map(([, may]) => may),
    ...ids.filter((id) => !MAY.has(id) && !RETIRED.includes(id)).map((id) => `permission ${id}`)];
}

const list = (things) => (things.length > 1 ? `${things.slice(0, -1).join(', ')} and ${things[things.length - 1]}` : things[0]);
const upper = (text) => text[0].toUpperCase() + text.slice(1);

function rankName(rank, ranks) {
  const own = ranks.find((r) => r.rank === rank);
  return (own && own.name) || RANKS[rank] || `rank ${rank}`;
}

// A rank's permissions, told as what it adds to the rank below when it holds all of that one's.
function told(rank, ranks) {
  const mine = allowed(rank.permissions);
  if (!mine.length) return 'Nothing';
  const below = ranks.find((r) => r.rank === rank.rank - 1);
  const theirs = below ? allowed(below.permissions) : [];
  if (!theirs.length || !theirs.every((may) => mine.includes(may))) return upper(list(mine));
  const more = mine.filter((may) => !theirs.includes(may));
  const all = `All that ${rankName(below.rank, ranks)} may`;
  return more.length ? `${all}, and ${list(more)}` : all;
}

function memberTable({ members, ranks }, byId, invited) {
  return table({
    rows: members.filter((m) => (m.rank === INVITED) === invited).sort((a, b) => b.rank - a.rank), filter: true,
    none: invited ? 'Nobody has an open invite.' : 'Nobody is in this club.',
    columns: [
      { title: 'Player', main: true, value: (m) => playerLink(byId.get(m.account) || { id: m.account, label: null }) },
      { title: 'Rank', value: (m) => rankName(m.rank, ranks) },
      { title: 'State', value: (m) => { const p = byId.get(m.account); return p && p.session ? tag('in', 'in') : 'out'; } },
    ],
  });
}

function removeFromChest(club, row, again) {
  const name = itemName(row.prefab);
  ask({
    title: `Remove ${name}?`, method: 'club.chest_remove', submit: 'Remove',
    text: `The ${row.officer ? 'officer' : 'club'} chest of ${club.name} has ${number(row.count)} in this slot. What you remove is gone for good. The club's log shows it as done by DEV, without your name.`,
    fixed: { club: String(club.id), officer: row.officer, slot: row.slot },
    fields: row.count > 1 ? [{ name: 'count', type: 'int', label: 'How many', optional: true, min: 1, max: row.count, placeholder: `All ${number(row.count)}` }] : [],
    done: (taken) => `Removed ${number(taken.count)} ${name}.`,
    then: again,
  });
}

function chests(club) {
  const get = () => read('club.chests', { club: String(club.id) });

  // Players move things meanwhile, so the slot is read again before it is touched.
  const remove = async (row, again) => {
    try {
      const { slots: held } = await get();
      const now = held.find((s) => s.officer === row.officer && s.slot === row.slot);
      if (now && now.prefab === row.prefab) { removeFromChest(club, now, again); return; }
      toast('That slot holds something else now.', 'refused');
    } catch (error) {
      toast(error.message, 'refused');
    }
    again();
  };

  const draw = ({ slots: held }, again) => {
    const body = el('div', { class: 'described' }, [false, true].map((officer) => {
      const rows = held.filter((s) => s.officer === officer);
      const title = officer ? 'Officer chest' : 'Club chest';
      return el('div', { class: 'described-part' },
        el('h3', {}, `${title}, ${plural(rows.length, 'slot')}`),
        table({
          rows, filter: true, more: 10, none: `The ${title.toLowerCase()} is empty.`,
          columns: [
            { title: 'Item', value: (s) => itemNode(s.prefab), main: true },
            { title: 'Count', value: (s) => number(s.count), end: true },
            { title: 'Slot', value: (s) => number(s.slot), end: true },
            { title: 'Path', value: (s) => s.prefab },
          ],
          buttons: can('club.chest_remove') ? (s) => el('button', { type: 'button', class: 'quiet', onclick: () => remove(s, again) }, 'Remove') : undefined,
        }));
    }));
    nameItems(body, held.map((s) => s.prefab));
    return body;
  };
  return live(get, draw, { lines: 4 }).node;
}

function oneClub({ report, byId, world }) {
  const { club, ranks } = report;
  const real = ranks.filter((r) => r.rank > 2 || allowed(r.permissions).length).sort((a, b) => b.rank - a.rank);
  const gone = `${club.name} is disbanded.`;
  return el('div', { class: 'page' },
    facts([['Kind', kind(club)], ['Members', number(club.members)], ['Invited', number(club.invites)], ['World', world(club.world)]]),
    section({ title: 'Members' }, memberTable(report, byId, false)),
    club.invites ? section({ title: 'Invited' }, memberTable(report, byId, true)) : null,
    can('club.chests') ? section({ title: 'Chests', text: 'What its two chests hold now.' }, chests(club)) : null,
    section({ title: 'What each rank may do' }, table({
      rows: real,
      columns: [
        { title: 'Rank', main: true, value: (r) => rankName(r.rank, ranks) },
        { title: 'In the game', value: (r) => SHOWN[r.rank] || RANKS[r.rank] },
        { title: 'May', value: (r) => told(r, ranks) },
        { title: 'Set by', value: (r) => (r.changed ? 'club' : 'game') },
      ],
    })),
    actions({
      title: 'Bring in a recorded world', text: 'Puts a recorded club world in place of this club\'s. The world has to be empty and closed.', method: 'club.import', submit: 'Bring in',
      fixed: { club: club.id },
      fields: [
        { name: 'folder', label: 'Folder', help: 'Its folder in club-worlds, beside the server\'s database.' },
        { name: 'replace', type: 'bool', optional: true, label: 'Lose what its players built', help: 'Without it, a world with changes or placed objects stays.' },
      ],
      confirm: { title: `Replace the world of ${club.name}?`, text: 'What stands there now is gone.', button: 'Replace' },
      done: (now) => `Done: ${plural(now.columns, 'map column')}, ${plural(now.zones, 'zone')} and ${plural(now.objects, 'object')}.`,
    }),
    actions({
      title: 'Disband the club', text: 'Ends it for every member. You can restore it from the list of clubs.', method: 'club.disband', submit: 'Disband',
      fixed: { club: String(club.id) },
      confirm: { title: `Disband ${club.name}?`, text: `Its ${plural(club.members, 'member')} are told and lose the club. Its world and chests are kept until you purge it.`, button: 'Disband' },
      done: () => gone, then: () => { toast(gone); go('#/clubs'); },
    }));
}

function club({ id }) {
  const get = async () => {
    const [report, all, world] = await Promise.all([read('club.show', { club: id }), people().catch(() => []), worldNames()]);
    view.querySelector('h1').textContent = report.club.name;
    document.title = `${report.club.name}, New Dawn admin`;
    return { report, world, byId: new Map(all.map((p) => [p.id, p])) };
  };
  const view = page({ title: 'Club', back: { href: '#/clubs', label: 'Clubs' } },
    can('club.show') ? load(get, oneClub, { lines: 6 }) : empty('You may not look into clubs from here.'));
  return view;
}

export const routes = { clubs, 'clubs/:id': club };

export const places = [
  { title: 'Clubs', words: 'guild list members ranks permissions', href: '#/clubs', method: 'club.list' },
  { title: 'A club\'s members and ranks', words: 'guild permissions show open a club', href: '#/clubs', method: 'club.show' },
  { title: 'Remove an item from a club chest', words: 'guild officer chest delete take away slot items', href: '#/clubs', method: 'club.chest_remove' },
  { title: 'Disband a club', words: 'guild delete close end', href: '#/clubs', method: 'club.disband' },
  { title: 'Restore a disbanded club', words: 'guild undo bring back master', href: '#/clubs', method: 'club.restore' },
  { title: 'Purge a disbanded club', words: 'guild delete for good world', href: '#/clubs', method: 'club.purge' },
  { title: 'Bring a recorded world into a club', words: 'guild import replace map capture', href: '#/clubs', method: 'club.import' },
];
