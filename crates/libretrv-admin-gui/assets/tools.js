// Test tools: puppets, which are players trvd runs itself, creatures beside anyone who is in, and
// a Shadow Tower run with the checks of its rooms.
import {
  META, actions, can, el, empty, facts, go, link, load, number, page, people, playerLink, plural, puppets, quick, read, refresh,
  section, sentence, table, tag, toast, words, worlds,
} from './ui.js';
import { FLOORS, creatures, mark, portalTable, refreshButton, spot, stack, thing } from './worlds.js';

const MODES = {
  idle: 'Standing', walking: 'Walking', following: 'Following', attacking: 'Attacking', fighting: 'Fighting', jumping: 'Jumping',
  wandering: 'Wandering', dead: 'Dead', gone: 'Out of its world',
};

// The kinds a player's bar has a slot for (COLLECTION_KINDS in trvd's built.rs).
const ON_BAR = ['ally', 'mount', 'magrider', 'flask', 'emblem', 'wings', 'tome', 'boat', 'sail', 'fishing_pole'];

function modeName(mode) {
  return MODES[mode] || words(mode);
}

function health(puppet) {
  return puppet.health_percent === null || puppet.health_percent === undefined ? undefined : `${number(puppet.health_percent)}%`;
}

function tabs(current) {
  return [
    ['', 'Puppets', can('puppet.list')],
    ['/creatures', 'Creatures', ['mob.spawn', 'mob.titan', 'mob.despawn', 'mob.kill'].some(can)],
    ['/tower', 'Shadow Tower', can('tower.run')],
    ['/load', 'Load test', can('bench.show')],
  ].filter(([, , served]) => served).map(([path, label]) => ({ href: `#/tools${path}`, label, current: path === current }));
}

const LEAD = 'For trying things without a second player.';

// ----- the puppets -------------------------------------------------------------------------

async function standIns() {
  const [all, everyone, places] = await Promise.all([puppets(), people(), worlds()]);
  return {
    everyone,
    all: all.map((p) => ({
      ...p,
      plays: everyone.find((one) => one.id === p.account) || { id: p.account },
      place: places.find((w) => w.id === p.world) || { id: p.world, name: `world ${p.world}` },
    })),
  };
}

function puppetList() {
  return page({ title: 'Test tools', lead: LEAD, tabs: tabs(''), actions: [refreshButton()] },
    section({ title: 'Puppets', text: 'A puppet is a player the server runs itself. It walks, fights and wears things as you tell it.' },
      load(standIns, ({ all, everyone }) => {
        const free = everyone.filter((p) => p.allowed && !p.session && !all.some((one) => one.account === p.id));
        return stack(
          table({
            rows: all, none: 'No puppet is in any world. Add one and it stands here.',
            open: (p) => `#/tools/puppet/${p.id}`,
            columns: [
              { title: 'Puppet', main: true, value: (p) => `Puppet ${p.id}` },
              { title: 'Plays', value: (p) => playerLink(p.plays) },
              { title: 'World', value: (p) => link(`#/worlds/${p.place.id}`, p.place.name) },
              { title: 'Doing', value: (p) => (['dead', 'gone'].includes(p.mode) ? mark(modeName(p.mode), 'bad') : modeName(p.mode)) },
              { title: 'Health', end: true, value: health },
              { title: 'Stands at', value: (p) => spot(p.position) },
            ],
          }),
          free.length ? actions({
            title: 'Add a puppet', method: 'puppet.add', submit: 'Add it', text: 'Puts a player who is out into a world, run by the server.',
            fields: [
              { name: 'account', label: 'Plays', type: 'select', options: free.map((p) => [String(p.id), p.name]), help: 'Any player who is out. They cannot log in while the puppet plays them.' },
              { name: 'visible', label: 'Players can see it', type: 'bool', help: 'When off, nobody sees it or hears it.' },
              { name: 'world', type: 'world', optional: true, placeholder: 'The hub' },
              { name: 'name', label: 'Shown under the name', optional: true, max: 64, placeholder: 'The player\'s own' },
            ],
            build: ({ account, ...rest }) => ({ account: Number(account), ...rest }),
            done: (p) => `Puppet ${p.id} is in.`, then: (p) => { toast(`Puppet ${p.id} is in.`); go(`#/tools/puppet/${p.id}`); },
          }) : can('puppet.add') ? el('p', { class: 'aside' }, 'A puppet plays someone who is out, and nobody is out now.') : null);
      }, { lines: 4 })));
}

// ----- one puppet --------------------------------------------------------------------------

const CLASSES = [
  ['knight', 'Knight'], ['gunslinger', 'Gunslinger'], ['faetrickster', 'Fae Trickster'], ['dracolyte', 'Dracolyte'], ['neonninja', 'Neon Ninja'],
  ['candybarbarian', 'Candy Barbarian'], ['icemage', 'Ice Sage'], ['shadowhunter', 'Shadow Hunter'], ['piratelord', 'Pirate Captain'],
  ['adventurer', 'Boomeranger'], ['tombraiser', 'Tomb Raiser'], ['lunarlancer', 'Lunar Lancer'], ['spirittank', 'Revenant'],
  ['chloromancer', 'Chloromancer'], ['dinotamer', 'Dino Tamer'], ['crimefighter', 'Vanguardian'], ['bard', 'Bard'], ['solarion', 'Solarion'],
];

function onePuppet({ id }) {
  return page({ title: `Puppet ${id}`, back: { href: '#/tools', label: 'Test tools' } },
    load(async () => {
      const [status, everyone, places] = await Promise.all([read('puppet.status', { puppet: Number(id) }), people(), worlds()]);
      return { status, everyone, places };
    }, drawPuppet, { lines: 6 }));
}

function drawPuppet({ status, everyone, places }) {
  const puppet = status.id;
  const here = places.find((w) => w.id === status.world);
  const plays = everyone.find((p) => p.id === status.account) || { id: status.account };
  const company = everyone.filter((p) => p.session && here && p.session.world === here.name);
  const now = el('div', { class: 'described' });

  // Every answer to an act is the puppet's new state, so only that part is drawn again.
  const answer = {
    method: 'puppet.act',
    done: (r) => (r.note ? sentence(r.note) : `Told it. Now: ${modeName(r.mode).toLowerCase()}.`),
    then: (r) => show(r),
  };
  const act = (kind, title, text, fields, make = (v) => v, more = {}) => ({
    ...answer, title, text, fields, submit: 'Do it', build: (v) => ({ puppet, action: { kind, ...make(v) } }), ...more,
  });
  const once = (kind, title) => quick({ ...answer, title, fixed: { puppet, action: { kind } } });
  const at = (v) => ({ x: v.at[0], y: v.at[1], z: v.at[2] });
  const where = { name: 'at', label: 'Where', type: 'vec3' };
  const show = (s) => now.replaceChildren(...puppetNow(s, here, (mob) => quick({
    ...answer, title: 'Follow', fixed: { puppet, action: { kind: 'follow', entity: mob.entity } },
  })));
  show(status);

  const again = el('button', { type: 'button', class: 'quiet', onclick: async () => {
    try { show(await read('puppet.status', { puppet })); } catch (error) { toast(error.message, 'refused'); }
  } }, 'Look again');
  const style = { name: 'style', label: 'Style', names: 'collectable', within: 'style', max: 256, placeholder: 'zq_hat[Zq].blueprint' };
  const skin = { name: 'costume', label: 'Costume', names: 'costume', max: 256, placeholder: 'knight_lvl3', help: 'One of its class that its account owns.' };
  const collected = () => {
    let kind = 'mount';
    return [
      { name: 'collection', label: 'Kind', type: 'select', options: META.collection_kinds.filter((one) => ON_BAR.includes(one)), value: kind, onchange: (value) => { kind = value; } },
      { name: 'prefab', label: 'Which', names: 'collectable', within: () => kind, placeholder: 'Type part of its name or path' },
    ];
  };
  const free = (list) => list.filter(Boolean);

  return el('div', { class: 'page' },
    section({ title: 'Now', actions: [again] },
      el('p', { class: 'aside' }, 'It plays ', playerLink(plays), status.visible ? ', and players can see it.' : ', and players cannot see or hear it.'), now),
    can('puppet.act') ? [
      section({ title: 'Move', actions: free([once('stop', 'Stop'), once('jump', 'Jump')]) }, actions(
        act('goto', 'Walk to a point', 'It walks there from where it stands.', [where], at),
        company.length ? act('follow', 'Follow a player', 'It walks after someone in the same world.', [{ name: 'entity', label: 'Player', type: 'select', options: company.map((p) => [p.label || `Player${p.id}`, p.name]) }]) : null,
        act('wander', 'Wander', 'It walks around at random until told something else.', [{ name: 'radius', label: 'Within blocks', type: 'float', value: 8, min: 1, max: META.limits.puppet_wander_max }]),
        act('teleport', 'Appear at a point', 'It is there at once, without walking.', [where], at),
        act('face', 'Turn', 'It turns to look another way.', [{ name: 'yaw_degrees', label: 'Degrees', type: 'float', help: '0 looks along z and 90 along x.' }]),
        act('world', 'Go to another world', 'It leaves this world and arrives in the other.', [{ name: 'world', type: 'world' }], (v) => v, { done: () => 'It is in the other world.', then: refresh }))),
      section({ title: 'Fight', actions: free([once('fight', 'Fight the nearest'), once('shoot', 'Shoot once'), once('ability', 'Use its class ability')]) }, actions(
        act('attack', 'Attack for a while', 'It keeps up its basic attack where it looks.', [{ name: 'seconds', type: 'float', value: 2, min: META.limits.puppet_attack_min_seconds, max: META.limits.puppet_attack_max_seconds }]),
        act('ability', 'Use another ability', 'It uses one ability of its bar once.', [
          { name: 'path', label: 'Ability', type: 'item', help: 'One that is on its bar.' },
          { name: 'aim', label: 'Aimed at', type: 'vec3', optional: true, help: 'Straight ahead when left empty.' },
        ]),
        act('spawn', 'Bring creatures to it', 'Creatures of one kind appear beside it.', [
          { name: 'mob', label: 'Creature', type: 'mob' }, { name: 'count', label: 'How many', type: 'int', value: 1, min: 1, max: META.limits.puppet_spawn_max },
        ]),
        act('titan', 'Bring a Titan to it', 'The boss of a Shadow Tower floor appears beside it.', [
          { name: 'floor', label: 'Titan', type: 'select', indexed: true, options: FLOORS }, { name: 'difficulty', type: 'select', options: 'tower_difficulties', value: 'normal' },
        ]))),
      section({ title: 'Look and wear' }, actions(
        act('class', 'Change class', 'It plays another class, given to it when it has not got it.', [{ name: 'class', type: 'select', options: CLASSES }]),
        act('equip', 'Put on gear', 'It wears a piece it holds.', [{ name: 'prefab', label: 'Piece', type: 'item', kind: 'equipment' }]),
        act('costume', 'Put on a costume', 'It wears a costume of its class.', [skin]),
        act('uncostume', 'Take off a costume', 'It wears its class\'s own look again.', [skin]),
        act('style', 'Put on a style', 'Its gear takes another look.', [style]),
        act('unstyle', 'Take off a style', 'Its gear shows its own look again.', [style]),
        act('choose', 'Put a collectable on its bar', 'It uses a mount, an ally, wings or another thing it collected.', collected()),
        act('unchoose', 'Take a collectable off its bar', 'It stops using it.', collected()))),
      section({ title: 'Talk' }, actions(
        act('say', 'Say something', 'The players of its world read it in chat.', [
          { name: 'text', label: 'Line', max: 200 },
          { name: 'channel', label: 'Heard', type: 'select', value: 'say', options: [['say', 'Over its head, by players near it'], ['world', 'By everyone in its world']] },
        ]),
        act('emote', 'Play an emote', 'It sits, waves, dances and more.', [{ name: 'emote', type: 'select', options: 'emotes' }]))),
    ] : null,
    section({ title: 'Clear up' }, actions(
      act('despawn', 'Remove creatures', 'Every creature brought to its world goes, without loot.', [], () => ({}), {
        submit: 'Remove them', danger: true,
        confirm: { title: 'Remove every creature brought to its world?', text: 'They vanish for everyone in that world and leave no loot.', button: 'Remove them' },
      }),
      {
        title: 'Remove this puppet', method: 'puppet.remove', fixed: { puppet }, submit: 'Remove it', text: 'It leaves its world, and its player can log in again.',
        confirm: { title: `Remove puppet ${puppet}?`, text: 'It leaves its world at once. You can add another later.', button: 'Remove it' },
        done: () => 'The puppet is gone.', then: () => { toast(`Puppet ${puppet} is gone.`); go('#/tools'); },
      })));
}

function puppetNow(s, here, follow) {
  return [
    facts([
      ['Doing', ['dead', 'gone'].includes(s.mode) ? tag(modeName(s.mode), 'bad') : modeName(s.mode)],
      ['Health', health(s)], ['Energy', s.energy === null || s.energy === undefined ? undefined : number(s.energy)],
      ['World', link(`#/worlds/${s.world}`, here && here.id === s.world ? here.name : `World ${s.world}`)],
      ['Stands at', spot(s.position)], ['Looks toward', `${number(s.yaw_degrees)} degrees`],
      ['Hits landed', `${number(s.hits_dealt)}, for ${number(s.damage_dealt)} damage`], ['Hits taken', number(s.hits_taken)], ['Kills', number(s.kills)],
      ['Last answer', s.note ? sentence(s.note) : undefined],
    ]),
    el('h3', {}, s.mobs.length ? `It sees ${plural(s.mobs.length, 'creature')}` : 'It sees no creature'),
    s.mobs.length ? table({
      rows: s.mobs, more: 8,
      columns: [
        { title: 'Creature', main: true, value: (m) => (m.asset_path ? thing(m.asset_path) : `Creature ${m.entity}`) },
        { title: 'Blocks away', end: true, value: (m) => number(m.distance, 1) },
        { title: 'Health', end: true, value: (m) => (m.dying ? 'Dying' : m.health === null || m.health === undefined ? 'Unknown' : number(m.health)) },
        { title: 'At', value: (m) => spot(m.position) },
      ],
      buttons: can('puppet.act') ? follow : undefined,
    }) : '',
    s.received.length ? el('details', {}, el('summary', {}, `The server sent it ${plural(s.received.reduce((sum, r) => sum + r.count, 0), 'message')}`), table({
      rows: s.received, more: 20,
      columns: [{ title: 'Message', main: true, value: (r) => r.name }, { title: 'Times', end: true, value: (r) => number(r.count) }],
    })) : '',
  ];
}

// ----- creatures ---------------------------------------------------------------------------

function creaturePage() {
  const get = async () => {
    const [everyone, stand] = await Promise.all([people(), can('puppet.list') ? puppets().catch(() => []) : []]);
    const name = (id) => (everyone.find((p) => p.id === id) || { name: `account ${id}` }).name;
    return [
      ...everyone.filter((p) => p.session && p.session.world).map((p) => ({ id: p.id, name: `${p.name}, in ${p.session.world}` })),
      ...stand.map((p) => ({ id: p.account, name: `${name(p.account)} (puppet ${p.id})` })),
    ];
  };
  return page({ title: 'Test tools', lead: LEAD, tabs: tabs('/creatures'), actions: [refreshButton()] },
    section({ title: 'Creatures', text: 'They appear beside anyone who is in, a puppet too.' },
      load(get, (who) => (who.length ? creatures(who) : empty('Nobody is in, so there is no one to bring creatures to.', can('puppet.add') ? link('#/tools', 'Add a puppet') : null)), { lines: 4 })));
}

// ----- the Shadow Tower --------------------------------------------------------------------

// The room kits of data/shadow_tower.yaml, by the part of their name after 'shadowdungeon_'.
const ROOMS = [
  ['', 'Shadow dungeon'], ['blackhole', 'Black hole'], ['caveruins', 'Cave ruins'], ['chains', 'Chains'], ['chocolate', 'Chocolate'], ['cityofbones', 'City of bones'],
  ['deeppurple', 'Deep purple'], ['despair', 'Despair'], ['fallenkingdom', 'Fallen kingdom'], ['frozencavern', 'Frozen cavern'], ['lightdarkness', 'Light darkness'],
  ['neonprison', 'Neon prison'], ['nightmare', 'Nightmare'], ['riverstyx', 'River Styx'], ['shadowtemple', 'Shadow temple'], ['shadowtemple2', 'Shadow temple 2'],
  ['train', 'Train'], ['tree', 'Tree'], ['underthesea', 'Under the sea'], ['titan', 'Titan'],
].map(([stem, label]) => [stem ? `shadowdungeon_${stem}` : 'shadowdungeon', label]);

function towerPage() {
  const out = el('div', { class: 'page' });
  return page({ title: 'Test tools', lead: LEAD, tabs: tabs('/tower'), actions: [refreshButton()] },
    section({ title: 'Shadow Tower run', text: 'Takes a player into a run of one room you choose and then the Titan of the floor, and checks that each room can be completed.' },
      load(people, (everyone) => {
        const inNow = everyone.filter((p) => p.session && p.session.world);
        if (!inNow.length) return empty('Nobody is in. A run needs a real player, a puppet cannot go.');
        return actions({
          title: 'Start a run', method: 'tower.run', submit: 'Take them in', open: true, text: 'The player leaves their world for the run at once.',
          fields: [
            { name: 'account', label: 'Player', type: 'select', options: inNow.map((p) => [String(p.id), `${p.name}, in ${p.session.world}`]) },
            { name: 'kit', label: 'Room', type: 'select', options: ROOMS },
            { name: 'floor', type: 'select', indexed: true, options: FLOORS },
            { name: 'difficulty', type: 'select', options: 'tower_difficulties', value: 'normal' },
            { name: 'seed', type: 'int', optional: true, min: 0, max: Number.MAX_SAFE_INTEGER, help: 'The same number lays the rooms out the same way.' },
          ],
          build: ({ account, ...rest }) => ({ account: Number(account), ...rest }),
          done: (r) => {
            const bad = r.rooms.filter((room) => room.why.length).length;
            return `${r.account.label || 'The player'} is in the run. ${bad ? `${plural(bad, 'room')} of ${number(r.rooms.length)} cannot be completed.` : 'Every room can be completed.'}`;
          },
          then: (r) => out.replaceChildren(...r.rooms.map(roomPart)),
        });
      })),
    out);
}

function roomPart(room, index) {
  const named = ROOMS.find(([kit]) => kit === room.kit);
  const portals = [
    ...room.teleporters.map((p) => ['Teleporter', p]), ...room.completions.map((p) => ['Opens once cleared', p]), ...(room.next ? [['To the next room', room.next]] : []),
  ];
  return section({ title: `Room ${index + 1}, ${named ? named[1] : room.next ? room.kit : 'the Titan'}` },
    room.why.length ? [el('p', {}, tag('Cannot be completed', 'bad')), room.why.map((why) => el('p', {}, sentence(why)))]
      : el('p', {}, 'It can be completed.'),
    facts([
      ['Players arrive at', spot(room.arrival)], ['Chest at the end', `${thing(room.chest[0])}, at ${spot(room.chest[1])}`],
      ['Chest of each totem', thing(room.quest_chest)], ['Way on', room.next ? undefined : 'None, it is the last room'],
    ]),
    table({
      rows: room.totems, none: 'It has no skull totems.',
      columns: [
        { title: 'Skull totem', main: true, value: (t) => (t.boss ? 'Boss totem, clears the room' : 'Quest totem') },
        { title: 'At', value: (t) => spot(t.at) },
        { title: 'Leaves its rewards at', value: (t) => spot(t.rewards) },
      ],
    }),
    portals.length ? portalTable(portals) : null);
}

// ----- the load test -----------------------------------------------------------------------

const DOING = { mix: 'A mix of all', walk: 'Walk near the spawn', fight: 'Fight', roam: 'Roam far out' };
const VERDICTS = { smooth: 'Smooth, players notice nothing', strained: 'Strained, it keeps up with little to spare', overloaded: 'Overloaded, moves come late or are lost' };

function measured(w) {
  const ms = (value) => (value === null || value === undefined ? undefined : `${number(value, 1)} ms`);
  return facts([
    ['Verdict', w.verdict === 'smooth' ? VERDICTS.smooth : tag(VERDICTS[w.verdict] || w.verdict, w.verdict === 'overloaded' ? 'bad' : 'wait')],
    ['Measured over', plural(Math.round(w.seconds), 'second')],
    ['Players in the world', number(w.players)], ['Creatures', `${number(w.mobs)}, ${number(w.mobs_awake)} of them awake`],
    ['The server\'s processor time', `${number(w.cpu_percent, 1)}% of one core`], ['The world\'s own thread', `${number(w.world_thread_percent, 1)}% busy`],
    ['One step of the world', ms(w.think_p99_ms)], ['Steps that began late', `${number(w.late_percent, 1)}%`],
    ['A move reaches another player in', ms(w.relay_p50_ms)], ['The slowest moves', ms(w.relay_p99_ms)],
    ['Sent to the test players', `${number(w.sent_kb_s, 1)} KB a second`], ['Dropped', number(w.dropped)], ['Memory', `${number(w.memory_mb)} MB`],
  ]);
}

function loadPage() {
  const LONGEST = META.limits.bench_players_max;
  return page({ title: 'Test tools', lead: LEAD, tabs: tabs('/load'), actions: [refreshButton()] },
    section({ title: 'Load test', text: 'Fills a world with players the server runs itself, to see how many it bears. Real players may see them, and a busy world is a poor place to test.' },
      load(() => read('bench.show', {}), (now) => {
        const runs = now.world !== null && now.world !== undefined;
        return stack(
          runs ? facts([
            ['World', link(`#/worlds/${now.world}`, now.world_name || `World ${now.world}`)], ['Test players', `${number(now.players)} of ${number(now.wanted)}`],
            ['Doing', DOING[now.activity] || words(now.activity)], ['Seen by players', now.hidden ? 'No' : 'Yes'],
            ['Stops by itself in', plural(Math.ceil(now.seconds_left / 60), 'minute')], ['Trouble', now.trouble ? sentence(now.trouble) : undefined],
          ]) : empty('No load test runs.'),
          runs && !now.window ? el('p', { class: 'aside' }, now.settling ? `The players settle in first. Look again in ${plural(now.settling, 'second')}.` : 'Nothing is measured yet. Look again in a moment.') : null,
          now.window ? measured(now.window) : null,
          runs ? quick({ title: 'Stop the test', method: 'bench.stop', fixed: {}, done: () => 'The test players leave.', then: refresh }) : null,
          actions(runs ? {
            title: 'Change how many', method: 'bench.set', submit: 'Change it', text: 'More players come, or some leave.',
            fields: [{ name: 'players', label: 'Test players', type: 'int', value: now.wanted, min: 1, max: LONGEST }],
            done: () => 'Told it. Look again in a moment.', then: refresh,
          } : {
            title: 'Start a load test', method: 'bench.set', submit: 'Start it', open: true, text: 'What the test players earn is wiped when it stops.',
            fields: [
              { name: 'world', type: 'world' },
              { name: 'players', label: 'Test players', type: 'int', value: 16, min: 1, max: LONGEST },
              { name: 'activity', label: 'What they do', type: 'select', options: Object.entries(DOING), value: 'mix' },
              { name: 'hidden', label: 'Keep them out of players\' sight', type: 'bool' },
              { name: 'minutes', label: 'Stop after minutes', type: 'int', value: 30, min: 1, max: 240 },
            ],
            done: () => 'The test players come in.', then: refresh,
          }));
      }, { lines: 4 })));
}

function toolsPage({ part = '' }) {
  const draw = { '': puppetList, creatures: creaturePage, tower: towerPage, load: loadPage }[part];
  return draw ? draw() : page({ title: 'Test tools', lead: LEAD, tabs: tabs(part) }, empty('Nothing lives at this address.', link('#/tools', 'Back to the test tools')));
}

export const routes = { 'tools/:part?': toolsPage, 'tools/puppet/:id': onePuppet };

const TOOLS = { href: '#/tools', where: 'Test tools, puppets' };
const BEASTS = { href: '#/tools/creatures', where: 'Test tools, creatures' };

export const places = [
  { title: 'Load test', words: 'benchmark bench stress capacity how many players performance', method: 'bench.show', href: '#/tools/load', where: 'Test tools, Load test' },
  { title: 'Puppets', words: 'bot fake npc test player stand in', method: 'puppet.list', ...TOOLS },
  { title: 'Add a puppet', words: 'bot fake test player create', method: 'puppet.add', ...TOOLS },
  { title: 'See how a puppet does', words: 'bot status health position', method: 'puppet.status', ...TOOLS },
  { title: 'Tell a puppet what to do', words: 'bot walk fight say follow emote class', method: 'puppet.act', ...TOOLS },
  { title: 'Remove a puppet', words: 'bot delete kick', method: 'puppet.remove', ...TOOLS },
  { title: 'Bring creatures', words: 'spawn mob monster enemy', method: 'mob.spawn', ...BEASTS },
  { title: 'Names of the creatures', words: 'mob monster list', method: 'mob.list', ...BEASTS },
  { title: 'Bring a Titan', words: 'spawn boss tower floor', method: 'mob.titan', ...BEASTS },
  { title: 'Kill creatures near a player', words: 'mob monster clear', method: 'mob.kill', ...BEASTS },
  { title: 'Remove brought creatures', words: 'despawn mob monster', method: 'mob.despawn', ...BEASTS },
  { title: 'Shadow Tower test run', words: 'dungeon room kit pinnacle', method: 'tower.run', href: '#/tools/tower', where: 'Test tools, Shadow Tower' },
];
