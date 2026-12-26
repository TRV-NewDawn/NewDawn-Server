// Worlds: the list, one world with its rules, builds and creatures, the hourly challenge and the
// PvP matches, and the leaderboards.
import {
  META, actions, can, duration, el, empty, facts, field, go, link, load, nameOf, notice, number, page, people, plate, playerLink,
  plural, puppets, quick, read, refresh, section, table, tag, toast, when, words, worlds,
} from './ui.js';
import { kindOf } from './overview.js';
import { mapPart } from './maps.js';
import { goalsPart } from './goals.js';
import { showcasePart } from './showcase.js';

// The names of the zone levels, 0 to 15, which the tiers of the adventure worlds share.
const LEVELS = ['Novice', 'Adept', 'Elite', 'Master', ...Array.from({ length: 12 }, (_, i) => `Uber ${i + 1}`)];
const SEED_MAX = 4294967295;

// The Titans of the Shadow Tower's floors, from data/shadow_tower.yaml and data/mobs.yaml.
export const FLOORS = ['Spike Walker', 'Weeping Prophet', 'Pinata God', 'Shadow Hydrakken', 'Dreadnought', 'Daughter of the Moon']
  .map((titan, i) => [String(i + 1), `Floor ${i + 1}, ${titan}`]);

export function spot(point) {
  return point.map((v) => Math.round(v * 10) / 10).join(', ');
}

// 'npc/shadow_knight' as 'Shadow knight'.
export function thing(prefab) {
  return words(String(prefab).split('/').pop());
}

export function stack(...children) {
  return el('div', { class: 'described' }, children);
}

// A tag in a cell, in a span so that it keeps its own width in a phone's table.
export function mark(text, tone) {
  return el('span', {}, tag(text, tone));
}

export function refreshButton() {
  return el('button', { type: 'button', class: 'quiet', onclick: refresh }, 'Refresh');
}

function nowhere(back) {
  return empty('Nothing lives at this address.', back);
}

function areaTabs(current) {
  const served = [
    ['', 'Worlds', can('world.list')],
    ['/events', 'Events', can('challenge.show') || can('pvp.show')],
    ['/goals', 'Goals', can('goals.list')],
    ['/showcase', 'Showcase', can('showcase.list')],
    ['/boards', 'Leaderboards', can('boards.show')],
  ].filter((tab) => tab[2]);
  return served.length > 1 ? served.map(([path, label]) => ({ href: `#/worlds${path}`, label, current: path === current })) : [];
}

// ----- the list ----------------------------------------------------------------------------

function worldTable(all, part) {
  const rows = [...all].sort((a, b) => b.players - a.players || (b.kind === 'hub') - (a.kind === 'hub')
    || (a.tier ?? 99) - (b.tier ?? 99) || a.name.localeCompare(b.name));
  return table({
    rows, filter: true, none: 'There are no worlds yet.',
    open: (w) => `#/worlds/${w.id}${part ? `/${part}` : ''}`,
    columns: [
      { title: 'World', main: true, value: (w) => w.name },
      { title: 'Kind', value: kindOf },
      { title: 'Players', end: true, value: (w) => (w.players ? mark(number(w.players), 'in') : '0') },
      { title: 'PvP', value: (w) => (w.pvp ? mark('On') : 'Off') },
      { title: 'Block protection', value: (w) => (w.protection ? 'On' : mark('Off')) },
    ],
  });
}

function makeWorld(all) {
  const free = LEVELS.map((name, tier) => [tier, name, name.toLowerCase().replace(' ', '-')])
    .filter(([tier, , name]) => !all.some((w) => w.tier === tier && w.name === name));
  const done = (made) => `Made ${made.name}.`;
  const then = (made) => { toast(done(made)); go(`#/worlds/${made.id}`); };
  const help = 'The number its ground is drawn from. Drawn at random when left empty.';
  return actions(
    free.length ? {
      title: 'Make a tier\'s world', method: 'world.create', submit: 'Make it',
      text: 'Adds the adventure world of a tier that has none.',
      fixed: { kind: 'adventure' },
      fields: [
        { name: 'tier', type: 'select', indexed: true, options: free.map(([tier, name]) => [String(tier), `Tier ${tier}, ${name}`]) },
        { name: 'seed', type: 'int', optional: true, min: 0, max: SEED_MAX, help },
      ],
      done, then,
    } : null,
    {
      title: 'Make a named world', method: 'world.create', submit: 'Make it',
      text: 'Adds an adventure world or a hub under a name of your own.',
      fields: [
        { name: 'name', max: 64, help: 'Letters, digits, - and _, starting with a letter.' },
        { name: 'kind', type: 'select', value: 'adventure', options: [['adventure', 'Adventure world'], ['hub', 'Hub']] },
        { name: 'seed', type: 'int', optional: true, min: 0, max: Number.MAX_SAFE_INTEGER, help },
      ],
      build: (v) => {
        if (!/^[A-Za-z][A-Za-z0-9_-]*$/.test(v.name)) throw new Error('The name takes letters, digits, - and _, and starts with a letter.');
        return v;
      },
      done, then,
    });
}

function worldList() {
  return page({ title: 'Worlds', lead: 'Choose a world to see who is in it, change its rules or build in it.', tabs: areaTabs(''), actions: [refreshButton()] },
    load(worlds, (all) => worldTable(all), { lines: 6 }),
    can('world.create') ? section({ title: 'Make a world' }, load(worlds, makeWorld, { lines: 2 })) : null);
}

// Where the search box leads for something done in a world: the list, each row opening `part`.
function chooseWorld({ part }) {
  return page({ title: 'Choose a world', lead: 'What you looked for is on the page of each world.', back: { href: '#/worlds', label: 'Worlds' } },
    load(worlds, (all) => worldTable(all, part), { lines: 6 }));
}

// ----- one world ---------------------------------------------------------------------------

async function worldNow(id) {
  const [all, everyone, stand] = await Promise.all([
    worlds(),
    people().catch(() => []),
    can('puppet.list') ? puppets().catch(() => []) : [],
  ]);
  const found = all.find((w) => String(w.id) === String(id));
  if (!found) return null;
  const inside = everyone.filter((p) => p.session && p.session.world === found.name);
  const names = new Map(everyone.map((p) => [p.id, p.name]));
  const puppetsHere = stand.filter((p) => p.world === found.id).map((p) => ({ ...p, name: names.get(p.account) || `account ${p.account}` }));
  return { world: found, hubs: all.filter((w) => w.kind === 'hub').length, everyone, inside, puppetsHere, count: Math.max(found.players, inside.length + puppetsHere.length) };
}

function oneWorld({ id, section: part = '' }) {
  return load(() => worldNow(id), (now) => {
    const back = { href: '#/worlds', label: 'Worlds' };
    if (!now) return page({ title: 'No such world', back }, empty('This world is not on the server. It may have ended.'));
    const { world, inside, puppetsHere } = now;
    const who = [...inside.map((p) => ({ id: p.id, name: p.name })), ...puppetsHere.map((p) => ({ id: p.account, name: `${p.name} (puppet ${p.id})` }))];
    const parts = [
      ['', 'Summary', true],
      ['map', 'Map', can('world.map')],
      ['build', 'Build', ['world.areas', 'world.protect', 'world.place_object', 'world.dungeons', 'world.reset'].some(can)],
      ['creatures', 'Creatures', (who.length || part === 'creatures') && ['mob.spawn', 'mob.titan', 'mob.despawn', 'mob.kill'].some(can)],
    ].filter(([, , served]) => served);
    const drawn = {
      '': summary,
      map: mapPart,
      build,
      creatures: () => (who.length ? section({ title: 'Creatures', text: 'They appear beside someone who is in this world.' }, creatures(who, { oneWorld: true }))
        : empty('Nobody is in this world. Creatures appear beside a player, so bring someone here first.')),
    }[parts.some(([key]) => key === part) ? part : 'none'] || (() => nowhere(link(`#/worlds/${world.id}`, 'Back to the world')));
    return page({
      title: world.name, lead: kindOf(world), back, actions: [refreshButton()],
      tabs: parts.length > 1 ? parts.map(([key, label]) => ({ href: `#/worlds/${world.id}${key ? `/${key}` : ''}`, label, current: key === part })) : [],
    }, present(now), drawn(now));
  }, { lines: 6 });
}

// trvd's seeds can be longer than a number holds exactly in a browser.
function seedText(seed) {
  return Number.isSafeInteger(seed) ? String(seed) : 'Too long to show here exactly';
}

// Who is in the world and what it is made of, above every section.
function present({ world, inside, puppetsHere, count }) {
  const standIn = (p) => el('a', { class: 'plate in', href: `#/tools/puppet/${p.id}` },
    el('span', { class: 'lamp', 'aria-hidden': 'true' }), el('strong', {}, `Puppet ${p.id}`), el('span', { class: 'plate-detail' }, `plays ${p.name}`));
  const named = inside.length + puppetsHere.length;
  const others = count - puppetsHere.length;
  const here = [others ? plural(others, 'player') : null, puppetsHere.length ? plural(puppetsHere.length, 'puppet') : null].filter(Boolean).join(' and ');
  return section({ title: here ? `${here} here` : 'Nobody is here' },
    named ? el('div', { class: 'rooms' },
      inside.map((p) => plate(p, { detail: duration((Date.now() - new Date(p.session.connected_since)) / 1000) })), puppetsHere.map(standIn))
      : count ? el('p', { class: 'aside' }, 'Who they are is not known now.') : null,
    facts([
      ['Tier', world.tier === undefined || world.tier === null ? undefined : `${world.tier}, ${LEVELS[world.tier] || 'unnamed'}`],
      ['Seed of its ground', seedText(world.seed)],
      ['Protected areas', world.areas && can('world.areas') ? link(`#/worlds/${world.id}/build`, number(world.areas)) : number(world.areas)],
    ]));
}

function summary({ world, hubs, everyone }) {
  return [section({ title: 'Rules' }, rules(world)), bring(world, hubs, everyone)];
}

// The two switches, each redrawn alone from what trvd answers.
function rules(world) {
  const holder = el('ul', { class: 'rows' });
  const draw = (w) => {
    const row = (name, method, on, text) => {
      const to = on ? 'off' : 'on';
      const button = quick({
        title: `Turn ${to}`, method, fixed: { world: w.id, enabled: !on },
        done: () => `${name} is ${to} in ${w.name}.`, then: (r) => draw(r.world),
      });
      if (button) button.setAttribute('aria-label', `Turn ${to} ${name}`);
      return el('li', {}, el('span', {}, el('strong', {}, `${name} is ${on ? 'on' : 'off'}. `), text), button);
    };
    holder.replaceChildren(
      row('PvP', 'world.pvp', w.pvp, w.pvp ? 'Every player here can hurt every other.' : 'Players here cannot hurt each other.'),
      row('Block protection', 'world.protection', w.protection, w.protection ? 'The blocks the game protects here cannot be mined.' : 'Every block here can be mined.'));
  };
  draw(world);
  return holder;
}

// With several hubs trvd does not say which one logins go to, so each can be chosen by itself.
function bring(world, hubs, everyone) {
  const inNow = everyone.filter((p) => p.session && p.session.world);
  const name = (id) => nameOf(everyone.find((p) => p.id === Number(id)) || Number(id));
  const list = actions(
    inNow.length ? {
      title: 'Bring a player here', method: 'world.tp', submit: 'Bring them',
      text: 'Moves someone who is in to this world, or to a point in it.',
      fields: [
        { name: 'account', label: 'Player', type: 'select', options: inNow.map((p) => [String(p.id), `${p.name}, ${p.session.world === world.name ? 'here already' : `in ${p.session.world}`}`]) },
        { name: 'position', label: 'To a point', type: 'vec3', optional: true, help: 'They arrive where everyone does when left empty.' },
      ],
      build: ({ account, ...rest }) => ({ account: Number(account), world: world.id, ...rest }),
      done: (r) => (r.changed ? `${name(r.account)} is on the way to ${world.name}.` : `${name(r.account)} moved within ${world.name}.`), then: refresh,
    } : null,
    world.kind === 'hub' && hubs === 1 ? null : {
      title: 'Start a player here', method: 'world.assign', submit: 'Start them here',
      text: 'A player\'s next logins land in this world, until the server restarts.',
      fixed: { world: world.id }, fields: [{ name: 'account', label: 'Player', type: 'account' }],
      done: (r) => `${name(r.account)} starts in ${world.name} from the next login on.`,
    },
    {
      title: 'Start a player as usual', method: 'world.assign', submit: 'Start them as usual',
      text: 'Undoes the choice of a world, so a player\'s next logins land in the usual hub.',
      fields: [{ name: 'account', label: 'Player', type: 'account' }],
      done: (r) => `${name(r.account)} starts in the usual hub from the next login on.`,
    });
  if (!list) return null;
  return section({ title: 'Bring someone', text: inNow.length || !can('world.tp') ? undefined : 'Nobody is in, so there is no one to bring now.' }, list);
}

// ----- building in a world -----------------------------------------------------------------

function build({ world, count }) {
  const adventure = world.kind === 'adventure';
  return [
    can('world.areas') ? protectedAreas(world) : null,
    can('world.place_object') ? section({ title: 'Objects' }, actions({
      title: 'Place an object', method: 'world.place_object', submit: 'Place it',
      text: 'Puts a chest, a station or another placeable thing in this world.',
      fixed: { world: world.id },
      fields: [
        { name: 'prefab', label: 'Object', type: 'item', kind: 'placeable', help: 'The item a player would place.' },
        { name: 'at', label: 'Where', type: 'ivec3' },
        { name: 'rotation', label: 'Turned', type: 'select', indexed: true, value: '0', options: [['0', 'Not turned'], ['1', 'A quarter turn'], ['2', 'Half a turn'], ['3', 'Three quarters of a turn']] },
      ],
      done: (r) => `Placed ${thing(r.object)} at ${spot(r.at)}.`,
    })) : null,
    adventure && can('world.dungeons') ? ground(world, count) : null,
    startOver(world, count, adventure),
  ];
}

function protectedAreas(world) {
  let again = () => {};
  const title = (a) => a.label || `Area ${a.id}`;
  const list = load(() => read('world.areas', { world: world.id }), (areas, run) => {
    again = run;
    return table({
      rows: areas, filter: true, none: 'No area is protected. Protect a box and players can no longer change the blocks in it.',
      columns: [
        { title: 'Area', main: true, value: title },
        { title: 'From corner', value: (a) => spot(a.aabb.min) },
        { title: 'To corner', value: (a) => spot(a.aabb.max) },
        { title: 'Added', value: (a) => when(a.created_at) },
      ],
      buttons: can('world.unprotect') ? (a) => quick({
        title: 'Remove', method: 'world.unprotect', fixed: { world: world.id, area_id: a.id },
        confirm: { title: `Remove the protection of "${title(a)}"?`, text: `Players can change the blocks from ${spot(a.aabb.min)} to ${spot(a.aabb.max)} again.`, button: 'Remove it' },
        done: () => 'The area is no longer protected.', then: () => again(),
      }) : undefined,
    });
  });
  return section({ title: 'Protected areas', text: 'Boxes of blocks that players cannot change.' }, list, actions({
    title: 'Protect a box', method: 'world.protect', submit: 'Protect it',
    text: 'Keeps the blocks between two corners as they are.',
    fields: [
      { name: 'from', label: 'One corner', type: 'ivec3' },
      { name: 'to', label: 'The opposite corner', type: 'ivec3' },
      { name: 'label', label: 'Name', optional: true, max: 64 },
    ],
    build: ({ from, to, label }) => ({
      world: world.id, ...(label ? { label } : {}),
      aabb: { min: from.map((v, i) => Math.min(v, to[i])), max: from.map((v, i) => Math.max(v, to[i])) },
    }),
    done: (a) => `Protected "${title(a)}", from ${spot(a.aabb.min)} to ${spot(a.aabb.max)}.`, then: () => again(),
  }));
}

const DUNGEON_KINDS = { lair: 'Lair', recipe: 'Recipe dungeon', crowd: 'Crowd', outpost: 'Outpost', dungeon: 'Large dungeon' };

// trvd says 'lair (cleared)' of one whose boss is dead.
function dungeonKind({ kind }) {
  const [name] = kind.split(' (');
  return `${DUNGEON_KINDS[name] || words(name)}${kind.includes('(cleared)') ? ', cleared' : ''}`;
}

function dungeonFacts(d, ...more) {
  return facts([
    ['Dungeon', d.kit], ['Kind', dungeonKind(d)], ['Biome', words(d.biome)], ['Stands at', spot(d.origin)],
    ['Players start at', spot(d.start)], ['Boss at', d.boss ? spot(d.boss) : 'No boss'],
    ['Covers', `x ${d.span[0]} to ${d.span[2]}, z ${d.span[1]} to ${d.span[3]}`], ...more,
  ]);
}

// The dungeons and the ground of an adventure world. One made under a name has neither, and only
// trvd's refusal tells it from the worlds without a tier that do.
function ground(world, count) {
  const both = () => el('div', { class: 'page' }, dungeons(world, count), can('world.zone') ? zone(world) : null);
  if (world.tier !== undefined && world.tier !== null) return both();
  const probe = () => read('world.dungeons', { world: world.id }).then(() => true, (error) => {
    if (error.message.includes('no adventure world of a tier')) return false;
    throw error;
  });
  return load(probe, (has) => (has ? both() : section({ title: 'Dungeons' }, el('p', { class: 'aside' }, 'A world made under a name has no dungeons.'))));
}

function dungeons(world, count) {
  let again = () => {};
  const placed = el('div', { class: 'outcome' });
  const list = load(() => read('world.dungeons', { world: world.id }), (found, run) => {
    again = run;
    return table({
      rows: found.dungeons, filter: true, more: 10, none: 'This world has no dungeons yet.',
      columns: [
        { title: 'Dungeon', main: true, value: (d) => d.kit },
        { title: 'Kind', value: dungeonKind },
        { title: 'Biome', value: (d) => words(d.biome) },
        { title: 'Stands at', value: (d) => spot(d.origin) },
        { title: 'Boss at', value: (d) => (d.boss ? spot(d.boss) : undefined) },
        { title: 'Placed by', value: (d) => (d.placed_by_admin ? mark('An admin') : 'The world') },
      ],
    });
  }, { lines: 5 });
  const place = !can('world.dungeon_place') ? null
    : count ? el('p', { class: 'aside' }, 'A dungeon can be placed only while nobody is in this world, puppets included.')
      : actions({
        title: 'Place a dungeon', method: 'world.dungeon_place', submit: 'Place it',
        text: 'Cuts a dungeon into the ground, at a spot or near where players arrive.',
        fields: [
          { name: 'any', label: 'Any one of a kind', type: 'select', value: 'lair', options: [['lair', 'A lair'], ['recipe', 'A recipe dungeon'], ['dungeon', 'A large dungeon']] },
          { name: 'named', label: 'Or one by its name', names: 'dungeon', optional: true, max: 64, help: 'A name from the list above. It wins over the kind.' },
          { name: 'at', label: 'Spot', type: 'ivec2', optional: true, help: 'Near where players arrive when left empty.' },
        ],
        build: ({ any, named, at }) => ({ world: world.id, kit: named || any, ...(at ? { at } : {}) }),
        done: (r) => `Placed ${r.dungeon.kit} at ${spot(r.dungeon.origin)}.`,
        then: (r) => { placed.replaceChildren(placedDungeon(r)); again(); },
      });
  return section({ title: 'Dungeons' }, list, place, placed);
}

function bossReached({ buried, sealed, linked }) {
  if (buried) return 'No, the boss is buried in blocks';
  if (sealed === undefined || sealed === null) return undefined;
  if (!sealed) return 'Yes, on foot';
  return linked ? 'Yes, by a portal' : 'No, no path or portal leads there';
}

function placedDungeon({ dungeon, portals }) {
  const all = [...portals.teleporters.map((p) => ['Teleporter', p]), ...portals.quest.map((p) => ['Opens at the end', p])];
  return stack(el('h3', {}, 'The dungeon you placed'), dungeonFacts(dungeon, ['Can players reach the boss', bossReached(portals)]),
    all.length ? portalTable(all) : null);
}

// `rows` are [what it is, the portal].
export function portalTable(rows) {
  return table({
    rows,
    columns: [
      { title: 'Portal', main: true, value: ([kind]) => kind },
      { title: 'At', value: ([, p]) => spot(p.at) },
      { title: 'Leads to', value: ([, p]) => spot(p.to) },
    ],
  });
}

function zone(world) {
  return section({ title: 'Ground' }, actions({
    title: 'Look at a spot', method: 'world.zone', submit: 'Look',
    text: 'Shows the biome, the height of the ground and the dungeon at a spot.',
    fields: [{ name: 'at', label: 'Spot', type: 'ivec2' }],
    build: ({ at: [x, z] }) => ({ world: world.id, x, z }),
    done: (r) => stack(facts([
      ['Spot', spot(r.at)], ['Biome', r.biome ? words(r.biome) : 'None, past the land'], ['Level', LEVELS[r.level] || String(r.level)],
      ['Ground height', r.height === undefined || r.height === null ? 'none' : String(r.height)],
      ['Dungeon', r.dungeon ? undefined : 'None here'],
    ]), r.dungeon ? [el('h3', {}, 'The dungeon here'), dungeonFacts(r.dungeon)] : null),
  }));
}

function startOver(world, count, adventure) {
  const regen = adventure && can('world.regen');
  const list = actions(
    {
      title: 'Discard all builds', method: 'world.reset', submit: 'Discard them', fixed: { world: world.id },
      text: 'Puts every changed block back and removes every placed object.',
      confirm: { title: `Discard every build in ${world.name}?`, text: 'Every block players changed goes back to what it was, and every placed object goes. This cannot be undone.', button: 'Discard them' },
      done: (r) => `Discarded ${plural(r.chunk_edits_removed, 'block edit')} and ${plural(r.objects_removed, 'placed object')} in ${world.name}.`, then: refresh,
    },
    regen && !count ? {
      title: 'Make the ground anew', method: 'world.regen', submit: 'Make it anew', fixed: { world: world.id },
      text: 'Draws another ground for this world. Its builds and placed dungeons go.',
      fields: [{ name: 'seed', label: 'New seed', type: 'int', optional: true, min: 0, max: SEED_MAX, help: 'The number the ground is drawn from. Drawn at random when left empty.' }],
      confirm: { title: `Make the ground of ${world.name} anew?`, text: 'Everything built in it and every dungeon placed in it goes. This cannot be undone.', button: 'Make it anew' },
      done: (r) => `${world.name} has new ground, and ${plural(r.edits_discarded, 'block edit')} went.`, then: refresh,
    } : null);
  if (!list && !regen) return null;
  return section({ title: 'Start over' }, list,
    regen && count ? el('p', { class: 'aside' }, 'The ground can be made anew only while nobody is in this world, puppets included.') : null);
}

// ----- creatures ---------------------------------------------------------------------------

const ROLES = [
  ['normal', 'Ordinary'], ['wave', 'One of a wave'], ['mini_boss', 'Miniboss'], ['boss', 'Boss'], ['dungeon_boss', 'Dungeon boss'], ['world_boss', 'World boss'], ['clone', 'Clone'],
];

// What can be done with creatures beside one of `who`, [{id, name}]: for a world's page
// (`oneWorld`, where they are all in it) and for the test tools.
export function creatures(who, { oneWorld: same = false } = {}) {
  const name = (id) => (who.find((p) => p.id === Number(id)) || { name: `account ${id}` }).name;
  const beside = { name: 'account', label: 'Beside', type: 'select', options: who.map((p) => [String(p.id), p.name]) };
  const build = ({ account, ...rest }) => ({ account: Number(account), ...rest });
  const brought = (r) => `${thing(r.mob)}: ${number(r.spawned)} beside ${name(r.account.id)}, shown to ${plural(r.shown_to, 'player')}.`;
  const killed = el('div', { class: 'outcome' });
  const get = async () => (can('mob.list') ? read('mob.list') : { available: true, spawn_max: META.limits.mob_spawn_max });
  return load(get, (mobs) => stack(
    mobs.available ? null : notice('plain', 'This server lacks the game files that creatures are made from, so none can be brought.'),
    actions(
      mobs.available ? {
        title: 'Bring creatures', method: 'mob.spawn', submit: 'Bring them', text: 'Creatures of one kind appear beside a player.',
        fields: [
          beside,
          { name: 'mob', label: 'Creature', type: 'mob' },
          { name: 'count', label: 'How many', type: 'int', value: 1, min: 1, max: mobs.spawn_max },
          { name: 'role', label: 'Strength', type: 'select', value: 'normal', options: ROLES },
        ],
        build, done: brought,
      } : null,
      mobs.available ? {
        title: 'Bring a Titan', method: 'mob.titan', submit: 'Bring it', text: 'The boss of a Shadow Tower floor appears beside a player.',
        fields: [
          beside,
          { name: 'floor', label: 'Titan', type: 'select', indexed: true, options: FLOORS },
          { name: 'difficulty', type: 'select', options: 'tower_difficulties', value: 'normal' },
        ],
        build, done: brought,
      } : null,
      {
        title: 'Kill creatures', method: 'mob.kill', submit: 'Kill them',
        text: 'Those near a player die as if the player had killed them, with their loot.',
        fields: [
          { ...beside, label: 'Near' },
          { name: 'reach', label: 'Within blocks', type: 'float', value: 32, min: 1 },
          { name: 'bosses', label: 'Dungeon bosses only', type: 'bool' },
        ],
        build,
        confirm: (v) => ({
          title: `Kill the ${v.bosses ? 'dungeon bosses' : 'creatures'} near ${name(v.account)}?`,
          text: `Those within ${number(v.reach, 1)} blocks die as kills of ${name(v.account)} and drop their loot. A dungeon whose boss dies counts as cleared.`, button: 'Kill them',
        }),
        done: (r) => (r.killed.length ? `Killed ${plural(r.killed.length, 'creature')} near ${name(r.account.id)}.` : `No creature was near ${name(r.account.id)}.`),
        then: (r) => killed.replaceChildren(r.killed.length ? table({
          rows: r.killed, more: 10,
          columns: [
            { title: 'Killed', main: true, value: (m) => thing(m.prefab) },
            { title: 'Dungeon boss', value: (m) => (m.boss ? 'Yes' : 'No') },
            { title: 'Fell at', value: (m) => spot(m.position) },
          ],
        }) : ''),
      }),
    killed,
    actions({
      title: 'Remove creatures', method: 'mob.despawn', submit: 'Remove them',
      text: `Every creature brought to ${same ? 'this' : 'a player\'s'} world goes, without loot.`,
      ...(same ? { fixed: { account: who[0].id } } : { fields: [{ ...beside, label: 'In the world of' }], build }),
      confirm: (v) => ({ title: same ? 'Remove every creature brought here?' : `Remove every creature brought to the world of ${name(v.account)}?`, text: 'They vanish for everyone in that world and leave no loot.', button: 'Remove them' }),
      done: (r) => (r.removed ? `Removed ${plural(r.removed, 'creature')}.` : 'There was none to remove.'),
    })), { lines: 4 });
}

// ----- events ------------------------------------------------------------------------------

function runPlace({ hub, zone_levels: levels }) {
  const sorted = [...levels].sort((a, b) => a - b);
  const name = (level) => LEVELS[level] || `tier ${level}`;
  const inRow = sorted.length > 2 && sorted.every((level, i) => level === sorted[0] + i);
  const tiers = !sorted.length ? null : sorted.length === LEVELS.length ? 'every adventure world'
    : inRow ? `the adventure worlds from ${name(sorted[0])} to ${name(sorted[sorted.length - 1])}`
      : `the adventure worlds ${sorted.map(name).join(', ')}`;
  return [hub ? 'the hub' : null, tiers].filter(Boolean).join(' and ');
}

function challenge(report, again) {
  const names = report.runs.map((run) => words(run.key)).join(' and ');
  const after = (text) => ({ done: () => text, then: () => { toast(text); again(); } });
  return stack(
    report.runs.length ? el('ul', { class: 'rows' }, report.runs.map((run) => el('li', {},
      el('span', {}, el('strong', {}, words(run.key)), ` in ${runPlace(run)}${report.forced ? ', started by an admin' : ''}`), el('span', {}, 'ends ', when(run.ends)))))
      : empty('No challenge is on now.'),
    facts([
      ['Next one starts', when(report.next_start)],
      ['This hour\'s challenge', report.stopped_until ? 'Called off' : undefined],
    ]),
    el('p', { class: 'aside' }, report.rotation.length ? `One is drawn each time from: ${report.rotation.map(words).join(', ')}.` : 'There is no challenge to draw from.'),
    actions(
      report.rotation.length ? {
        title: 'Start a challenge now', method: 'challenge.start', submit: 'Start it',
        text: report.runs.length ? 'Runs one in the hub and every adventure world, in place of the one on now.' : 'Runs one in the hub and every adventure world.',
        fields: [
          { name: 'key', label: 'Challenge', type: 'select', options: report.rotation.map((key) => [key, words(key)]) },
          { name: 'minutes', type: 'int', value: 20, min: 1, max: 120 },
        ],
        ...after('The challenge is on.'),
      } : null,
      report.runs.length ? {
        title: 'Stop the challenge', method: 'challenge.stop', submit: 'Stop it', text: `Ends ${names} in every world at once.`,
        confirm: { title: `Stop ${names}?`, text: 'It ends in every world at once. The next scheduled one starts as usual.', button: 'Stop it' },
        ...after('The challenge is over.'),
      } : null));
}

// The modes of data/minigames.yaml.
export const PVP_MODES = [
  ['dm_10', 'Everyone for themselves, up to 10 players'], ['dm_2', 'One against one'],
  ['teamdm_3v3', 'Teams, 3 against 3'], ['teamdm_5v5', 'Teams, 5 against 5'],
];
const PVP_PHASES = {
  lobby: 'Waiting for players', starting: 'About to start', playing: 'Being played', over: 'Over', 'going home': 'Players are going back to the hub',
};

function modeName(mode) {
  return (PVP_MODES.find(([key]) => key === mode) || [mode, words(mode)])[1];
}

function match(m, names, all) {
  const place = all.find((w) => w.id === m.world);
  return el('div', { class: 'described-part' }, el('h3', {}, modeName(m.mode)),
    facts([
      ['Now', PVP_PHASES[m.phase] || words(m.phase)], ['Won at', plural(m.kills, 'kill')], ['Lasts at most', duration(m.seconds)],
      ['Map', m.map], ['World', place ? link(`#/worlds/${place.id}`, place.name) : undefined],
    ]),
    table({
      rows: [...m.players].sort((a, b) => b.kills - a.kills || a.deaths - b.deaths), none: 'Nobody has joined yet.',
      columns: [
        { title: 'Player', main: true, value: (p) => playerLink({ id: p.account, label: names.get(p.account) }) },
        ...(m.mode.startsWith('team') ? [{ title: 'Team', end: true, value: (p) => number(p.team + 1) }] : []),
        { title: 'Kills', end: true, value: (p) => number(p.kills) },
        { title: 'Deaths', end: true, value: (p) => number(p.deaths) },
      ],
    }));
}

function events() {
  let again = () => {};
  const matches = async () => {
    const [on, everyone, all] = await Promise.all([read('pvp.show'), people().catch(() => []), worlds().catch(() => [])]);
    return { on, all, names: new Map(everyone.map((p) => [p.id, p.name])) };
  };
  if (!can('challenge.show') && !can('pvp.show')) return page({ title: 'Events' }, nowhere(link('#/worlds', 'Back to the worlds')));
  return page({ title: 'Events', tabs: areaTabs('/events'), actions: [refreshButton()] },
    can('challenge.show') ? section({ title: 'Hourly challenge', text: 'A short contest that starts every hour, for players of mastery level 10 and up.' },
      load(() => read('challenge.show'), challenge, { lines: 4 })) : null,
    can('pvp.show') ? section({ title: 'PvP matches', text: 'Players of mastery level 10 and up fight each other in a world made for the match.' },
      load(matches, ({ on, names, all }, run) => {
        again = run;
        return on.length ? stack(on.map((m) => match(m, names, all))) : empty('No match is on now. Open one and its portal appears in the hub.');
      }),
      actions({
        title: 'Open a match', method: 'pvp.open', submit: 'Open it', text: 'Its portal stands in the hub while the match waits for players.',
        fields: [
          { name: 'mode', label: 'Kind of match', type: 'select', options: PVP_MODES },
          { name: 'kills', label: 'Kills to win', type: 'int', optional: true, min: 1, max: 500, placeholder: 'as usual' },
          { name: 'minutes', type: 'int', optional: true, min: 1, max: 60, placeholder: '5' },
          { name: 'map', names: 'pvp_map', optional: true, max: 64, placeholder: 'The usual arena', help: 'The name of a PvP map file, such as e_g_pvp_arena[teekaym].' },
        ],
        done: (m) => `The match is open. ${modeName(m.mode)}.`, then: () => again(),
      })) : null);
}

// ----- leaderboards ------------------------------------------------------------------------

// The boards the server's own files name. The others are asked for by number.
const BOARDS = [
  [1, 'Mastery'], [20, 'Geode mastery'], [100, 'Mastery and Geode mastery together'], [3, 'Enemies killed'],
  [10019, 'Experience gained in the week'], [10012, 'Infinium mined in the week'],
  [50000, 'Paragon levels of all classes'], [5015, 'Paragon levels of the Vanguardian'],
];

function boardName(board) {
  const named = BOARDS.find(([id]) => id === board);
  if (named) return named[1];
  return board < 0 ? `Shadow Tower times, board ${board}` : `Board ${board}`;
}

function clock(seconds) {
  const s = Math.round(seconds);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

function boardPicker(board) {
  const known = BOARDS.some(([id]) => id === board);
  const other = field({ name: 'number', label: 'Number', type: 'int', min: -18, value: known ? undefined : board, help: 'The Shadow Tower\'s are -1 to -18.' });
  const list = field({
    name: 'board', label: 'Leaderboard', type: 'select', value: known ? String(board) : 'other',
    options: [...BOARDS.map(([id, name]) => [String(id), name]), ['other', 'Another, by its number']],
    onchange: (value) => { other.node.hidden = value !== 'other'; },
  });
  other.node.hidden = known;
  const show = (event) => {
    event.preventDefault();
    try {
      const chosen = list.read() === 'other' ? other.read() : Number(list.read());
      if (chosen === undefined) throw new Error('This is needed.');
      go(`#/worlds/boards/${chosen}`);
    } catch (error) {
      other.say(error.message);
      other.focus();
    }
  };
  return el('form', { class: 'form', novalidate: true, onsubmit: show }, list.node, other.node,
    el('div', { class: 'form-end' }, el('button', { type: 'submit', class: 'main' }, 'Show it')));
}

function clearing(board, rows, again) {
  const said = (r) => `Cleared ${plural(r.removed ?? 0, 'score')}.`;
  const then = (r) => { toast(said(r)); again(); };
  const name = (id) => nameOf(rows.find((r) => r.account.id === id).account);
  return section({ title: 'Clear scores' }, actions(
    {
      title: 'Clear one score', method: 'boards.clear', submit: 'Clear it', text: 'Removes a player from this board for the current period.',
      fields: [{ name: 'account', label: 'Player', type: 'select', options: rows.map((r) => [String(r.account.id), nameOf(r.account)]) }],
      build: ({ account }) => ({ board, account: Number(account) }),
      confirm: ({ account }) => ({ title: `Clear the score of ${name(account)}?`, text: `They lose their place on "${boardName(board)}" for this period. This cannot be undone.`, button: 'Clear it' }),
      done: said, then,
    },
    {
      title: 'Clear the whole board', method: 'boards.clear', submit: 'Clear the board', text: 'Removes every score of the current period.',
      fixed: { board },
      confirm: { title: `Clear "${boardName(board)}"?`, text: `Every score of this period goes, ${number(rows.length)} in all. This cannot be undone.`, button: 'Clear the board' },
      done: said, then,
    }));
}

function boards({ board: asked = '1', period }) {
  const board = Number(asked);
  const last = period === 'last';
  const top = { title: 'Leaderboards', tabs: areaTabs('/boards') };
  if (!can('boards.show')) return page(top, nowhere(link('#/worlds', 'Back to the worlds')));
  if (!Number.isInteger(board)) return page(top, empty('A leaderboard goes by a number.', link('#/worlds/boards', 'Back to the leaderboards')));
  return page(top, boardPicker(board),
    load(() => read('boards.show', { board, last }), ({ rows, period_ends: ends }, again) => el('div', { class: 'page' },
      section({
        title: boardName(board),
        actions: ends || last ? [link(`#/worlds/boards/${board}${last ? '' : '/last'}`, last ? 'Show the current period' : 'Show the period before')] : [],
      }, stack(
        el('p', { class: 'aside' }, last ? ['This period ended ', when(ends), '.'] : ends ? ['It starts again ', when(ends), '.'] : 'It never starts again: it ranks what players have now.'),
        table({
          rows, filter: true, none: last ? 'Nobody had a score in that period.' : 'Nobody has a score yet.',
          columns: [
            { title: 'Rank', value: (r) => number(r.rank) },
            { title: 'Player', main: true, value: (r) => playerLink(r.account) },
            { title: board < 0 ? 'Time' : 'Score', end: true, value: (r) => (board < 0 ? clock(r.score) : number(r.score, 2)) },
          ],
        }))),
      last || !ends || !rows.length || !can('boards.clear') ? null : clearing(board, rows, again)), { lines: 6 }));
}

export const routes = {
  worlds: worldList,
  'worlds/events': events,
  'worlds/goals/:id?': ({ id }) => page({ title: 'Community goals', lead: 'What all players work toward together.', tabs: areaTabs('/goals'), actions: [refreshButton()] }, goalsPart(id)),
  'worlds/showcase/:round?/:build?': (at) => page({ title: 'Build showcase', lead: 'Builds that players show on the website and vote on.', tabs: areaTabs('/showcase'), actions: [refreshButton()] }, showcasePart(at)),
  'worlds/boards/:board?/:period?': boards,
  'worlds/choose/:part?': chooseWorld,
  'worlds/:id/:section?': oneWorld,
};

const inWorld = (title, search, method, part = '') => ({ title, words: search, method, href: `#/worlds/choose${part}`, where: 'Worlds, in one world' });
const EVENTS = { href: '#/worlds/events', where: 'Worlds, events' };
const RANKS = { href: '#/worlds/boards', where: 'Worlds, leaderboards' };

export const places = [
  { title: 'All worlds', words: 'list hub adventure', method: 'world.list', href: '#/worlds' },
  { title: 'Make a world', words: 'create new tier uber novice', method: 'world.create', href: '#/worlds' },
  inWorld('Bring a player to a world', 'teleport tp move summon', 'world.tp'),
  inWorld('Choose where a player logs in', 'assign start spawn login world', 'world.assign'),
  inWorld('Turn PvP on or off', 'fight damage players', 'world.pvp'),
  inWorld('Turn block protection on or off', 'mine grief edit', 'world.protection'),
  inWorld('Protected areas', 'protect box region claim grief', 'world.areas', '/build'),
  inWorld('Protect a box of blocks', 'area region claim lock', 'world.protect', '/build'),
  inWorld('Remove a protected area', 'unprotect unlock', 'world.unprotect', '/build'),
  inWorld('Place an object', 'chest station build prefab', 'world.place_object', '/build'),
  inWorld('Live map of a world', 'where players dungeons cleared stream', 'world.map', '/map'),
  inWorld('Public link to a world\'s map', 'stream event share url', 'world.map_link', '/map'),
  inWorld('Dungeons of a world', 'lair list boss', 'world.dungeons', '/build'),
  inWorld('Place a dungeon', 'lair kit recipe', 'world.dungeon_place', '/build'),
  inWorld('Look at a spot of a world', 'zone biome height column', 'world.zone', '/build'),
  inWorld('Discard all builds of a world', 'reset wipe edits undo blocks', 'world.reset', '/build'),
  inWorld('Make a world\'s ground anew', 'regenerate regen seed', 'world.regen', '/build'),
  { title: 'Hourly challenge', words: 'event contest rotation', method: 'challenge.show', ...EVENTS },
  { title: 'Start a challenge', words: 'event contest run', method: 'challenge.start', ...EVENTS },
  { title: 'Stop the challenge', words: 'event contest end', method: 'challenge.stop', ...EVENTS },
  { title: 'PvP matches', words: 'deathmatch arena score', method: 'pvp.show', ...EVENTS },
  { title: 'Open a PvP match', words: 'deathmatch arena battle team', method: 'pvp.open', ...EVENTS },
  { title: 'Community goals', words: 'goal together ore target progress', method: 'goals.list', href: '#/worlds/goals', where: 'Worlds, goals' },
  { title: 'Build showcase', words: 'builds cornerstone club world vote picture round moderate', method: 'showcase.list', href: '#/worlds/showcase', where: 'Worlds, showcase' },
  { title: 'Set a community goal', words: 'goal together target gift', method: 'goals.save', href: '#/worlds/goals', where: 'Worlds, goals' },
  { title: 'Leaderboards', words: 'rank score top board', method: 'boards.show', ...RANKS },
  { title: 'Clear a leaderboard', words: 'reset score rank cheat', method: 'boards.clear', ...RANKS },
];
