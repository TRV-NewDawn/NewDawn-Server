// A player's progress: what is true now for each part of it, beside the way to change it.
import {
  META, actions, can, columns, el, empty, facts, form, nameOf, number, plural, quick, read, section, table, tag, when, words,
} from './ui.js';
import { arrives, ask, live, saying } from './give.js';

// 'BoxesOpened' or '$Title_EarlyBird' as 'Boxes opened' and 'Early bird'.
function spaced(name) {
  return words(String(name).replace(/^\$?Title_/, '').replace(/([a-z])(?=[A-Z0-9])|(\d)(?=[A-Z])/g, '$1$2 ').toLowerCase());
}

// What `method` tells of the player, drawn again after a change; null when trvd serves it not.
function now(player, method, draw) {
  return can(method) ? live(() => read(method, { account: player.id }), draw) : null;
}

function some(values) {
  if (!Object.keys(values).length) throw new Error('Fill in at least one of them.');
  return values;
}

// ----- levels ------------------------------------------------------------------------------

// The classes by the name trvd takes, with the name the game shows.
const CLASSES = {
  knight: 'Knight', gunslinger: 'Gunslinger', faetrickster: 'Fae Trickster', dracolyte: 'Dracolyte', neonninja: 'Neon Ninja', candybarbarian: 'Candy Barbarian',
  icemage: 'Ice Sage', shadowhunter: 'Shadow Hunter', piratelord: 'Pirate Captain', adventurer: 'Boomeranger', tombraiser: 'Tomb Raiser',
  lunarlancer: 'Lunar Lancer', spirittank: 'Revenant', chloromancer: 'Chloromancer', dinotamer: 'Dino Tamer', crimefighter: 'Vanguardian', bard: 'Bard',
  solarion: 'Solarion',
};
export const className = (key) => CLASSES[key] || words(key);
const classOptions = () => Object.entries(CLASSES).sort((a, b) => a[1].localeCompare(b[1]));
const TRACKS = { trv: 'New Dawn', geode: 'Geode', battle: 'Battle' };
const SYSTEMS = { standard: 'Star Chart', gearcrafting: 'Gearcrafting', fishing: 'Fishing', runecrafting: 'Runecrafting' };
const systemName = (key) => SYSTEMS[key] || words(key);

function mastery(player) {
  const { limits } = META;
  const fixed = { account: player.id };
  const played = { name: 'class', type: 'select', optional: true, placeholder: 'The one they play now', options: classOptions() };
  const track = { name: 'track', type: 'select', label: 'Kind', options: Object.entries(TRACKS) };
  const level = (l) => (l.paragon ? `level ${l.level}, paragon ${number(l.paragon)}` : `level ${l.level}`);
  const classDone = (r) => `${className(r.class)}: ${level(r.before)} before, ${level(r.after)} now. ${arrives(r.online)}`;
  const masteryDone = (r, p) => `${TRACKS[p.track]} mastery: level ${number(r.before.level)} before, ${number(r.after.level)} now. Power rank ${number(r.power_rank)}.`;
  const list = actions(
    {
      title: 'Give class experience', text: 'As if they had earned it in play.', method: 'xp.grant', submit: 'Give', fixed,
      fields: [{ name: 'amount', type: 'int', label: 'How much', min: 1, max: limits.xp_grant_max }, played], done: classDone,
    },
    {
      title: 'Set a class level', text: 'Puts one class at a level.', method: 'level.set', submit: 'Set', fixed,
      fields: [{ name: 'level', type: 'int', min: 1, max: limits.class_level_max, placeholder: `1 to ${limits.class_level_max}` }, played], done: classDone,
    },
    {
      title: 'Give mastery points', text: 'Mastery grows with what a player collects and finishes.', method: 'mastery.grant', submit: 'Give', fixed,
      fields: [{ name: 'amount', type: 'int', label: 'How many', min: 1, max: limits.mastery_grant_max }, track], done: masteryDone,
    },
    {
      title: 'Set a mastery level', text: 'Puts one kind of mastery at a level.', method: 'mastery.set', submit: 'Set', fixed,
      fields: [{ name: 'level', type: 'int', min: 0, max: limits.mastery_level_max, help: `At most ${number(limits.mastery_level_max)} for New Dawn, 100 for Geode and 50 for Battle.` }, track],
      done: masteryDone,
    },
    {
      title: 'Set a subclass', text: 'A second class whose bonus they get. They must own both, and nothing is paid.', method: 'subclass.set', submit: 'Set', fixed,
      fields: [{ name: 'class', type: 'select', options: classOptions() }, { name: 'subclass', type: 'select', optional: true, placeholder: 'None', options: classOptions() }],
      build: (values) => {
        if (values.class === values.subclass) throw new Error('A class cannot be its own subclass.');
        return values;
      },
      done: (r) => (r.subclass ? `${className(r.class)} has ${className(r.subclass)} as its subclass now.` : `${className(r.class)} has no subclass now.`),
    });
  return list && section({ title: 'Class and mastery', text: 'The server does not tell their levels here, but each change shows the level before and after it.' }, list);
}

function trees(player) {
  const fixed = { account: player.id };
  let [tree] = Object.keys(SYSTEMS);
  const give = actions({
    title: 'Give a star', text: 'Lights one for free, or only opens it. Its reward is not paid.', method: 'progression.set', submit: 'Give', fixed,
    fields: [
      { name: 'system', type: 'select', label: 'Tree', options: Object.entries(SYSTEMS), onchange: (value) => { tree = value; } },
      { name: 'node', label: 'Star', names: 'star', within: () => tree, placeholder: 'gl.pve.b.0', help: 'Its name in the game files, such as gl.pve.b.0.' },
      { name: 'action', type: 'select', label: 'What', options: [['upgrade', 'Light it'], ['unlock', 'Only open it']] },
    ],
    done: (r, p) => `${p.action === 'unlock' ? 'Opened' : 'Lit'} ${p.node} for ${nameOf(r.account)}. ${arrives(r.online)}`,
    then: () => list && list.again(),
  });
  const list = now(player, 'progression.show', ({ systems }, again) => {
    const choice = give && give.querySelector('select');
    if (choice) for (const { system } of systems) if (![...choice.options].some((o) => o.value === system)) choice.append(el('option', { value: system }, systemName(system)));
    return table({
      rows: systems.flatMap((s) => [...new Set([...s.upgrades, ...s.unlocked])].map((node) => ({ system: s.system, node, taken: s.upgrades.includes(node) }))),
      more: 10, filter: true, none: 'Nothing is lit in the Star Chart or the other trees yet.',
      columns: [
        { title: 'Star', value: (n) => n.node, main: true }, { title: 'Tree', value: (n) => systemName(n.system) }, { title: 'State', value: (n) => (n.taken ? 'lit' : 'open') },
      ],
      buttons: can('progression.set') ? (n) => quick({
        title: 'Clear a star', label: 'Clear', method: 'progression.set', fixed: { ...fixed, system: n.system, node: n.node, action: 'clear' },
        confirm: { title: `Clear ${n.node} for ${player.name}?`, text: 'What is lit under it goes out too.', button: 'Clear' },
        done: () => `Cleared ${n.node}.`, then: again,
      }) : undefined,
    });
  });
  if (!list && !give) return null;
  return section({ title: 'Star Chart and other trees', text: 'The stars they hold, each under its name in the game files.' }, list && list.node, give);
}

// ----- goals -------------------------------------------------------------------------------

const RANKS = { 0: 'Bronze', 1: 'Silver', 6: 'Trovium' };
const rankName = (rank) => `Tier ${rank + 1}${RANKS[rank] ? ` (${RANKS[rank]})` : ''}`;
// A group such as 'boxesopenedbadge' runs its words together, but the counter it goes by does not.
function badgeName({ group, next }) {
  const stem = group.replace(/_?badge$/, '');
  const [, counter = ''] = /^rank \d+: ([A-Z]\w+)/.exec(next || '') || [];
  return counter.toLowerCase() === stem.toLowerCase() ? spaced(counter) : words(stem);
}
// The parts of 'rank 2: BoxesOpened 40 of 100'.
function nextTier(text) {
  const found = /^rank (\d+): (.*)$/.exec(text || '');
  return found && { rank: Number(found[1]), goal: found[2].replace(/^[A-Z]\w+/, spaced).replace(/\d{4,}/g, (n) => number(n)) };
}

function badges(player) {
  const list = now(player, 'badges.list', ({ groups }, again) => table({
    rows: groups, more: 10, filter: true, none: 'The game files on this server hold no badges.',
    columns: [
      { title: 'Badge', value: (b) => badgeName(b), main: true },
      { title: 'Highest tier', value: (b) => el('span', {}, b.paid === null ? 'none yet' : rankName(b.paid), b.waiting ? [' ', tag('waits in Claims', 'wait')] : null) },
      { title: 'Next', value: (b) => { const next = nextTier(b.next); return next ? next.goal : b.next || 'all tiers done'; } },
    ],
    buttons: can('badges.grant') ? (b) => {
      const next = nextTier(b.next);
      return next && quick({
        title: 'Give a badge tier', label: `Give tier ${next.rank + 1}`, method: 'badges.grant', fixed: { account: player.id, group: b.group, rank: next.rank },
        done: () => `Gave ${rankName(next.rank).toLowerCase()} of ${badgeName(b)}.`, then: again,
      });
    } : undefined,
  }));
  return list && section({ title: 'Badges', text: 'Each badge has tiers. Giving the next one pays it as playing would, into Claims when their bag is full.' }, list.node);
}

const COLOURS = Array.from({ length: 9 }, (_, i) => [String(i + 1), { 1: 'Colour 1 (loyalty)', 9: 'Colour 9 (fishy blue)' }[i + 1] || `Colour ${i + 1}`]);
const colourName = (n) => (COLOURS[n - 1] ? COLOURS[n - 1][1] : `Colour ${n}`);
const WORN = { prefix: 'before the name', suffix: 'after the name', both: 'before and after the name' };

function titles(player) {
  const fixed = { account: player.id };
  const take = (what, params, again) => quick({
    title: 'Take a title', label: 'Take', method: 'titles.grant', fixed: { ...fixed, ...params, remove: true },
    confirm: { title: `Take ${what} from ${player.name}?`, text: 'You can give it back here.', button: 'Take' }, done: () => `Took ${what}.`, then: again,
  });
  const list = now(player, 'titles.list', (r, again) => el('div', { class: 'described' },
    table({
      rows: r.titles, more: 10, filter: true, none: 'They own no title yet.',
      columns: [
        { title: 'Title', value: (t) => spaced(t.title), main: true }, { title: 'Worn', value: (t) => WORN[t.worn] || 'no' }, { title: 'Favourite', value: (t) => (t.favorite ? 'yes' : 'no') },
        { title: 'Internal name', value: (t) => t.title },
      ],
      buttons: can('titles.grant') ? (t) => take(spaced(t.title), { title: t.title }, again) : undefined,
    }),
    table({
      rows: r.colours, none: 'They hold no name colour now.',
      columns: [
        { title: 'Name colour', value: (c) => colourName(c.colour), main: true }, { title: 'Shown now', value: (c) => (c.colour === r.preferred ? 'yes' : 'no') },
        { title: 'Runs out', value: (c) => when(c.expires_at) },
      ],
      buttons: can('titles.grant') ? (c) => take(colourName(c.colour), { colour: c.colour }, again) : undefined,
    })));
  const then = () => list && list.again();
  if (!list && !can('titles.grant')) return null;
  return section({ title: 'Titles and name colours', text: 'A title stands beside the player\'s name, and a name colour lasts for some days.' }, list && list.node,
    actions(
      {
        title: 'Give a title', text: 'One title to wear.', method: 'titles.grant', submit: 'Give', fixed,
        fields: [{ name: 'title', names: 'title', placeholder: 'metric_enemykills_1', help: 'Its name, such as Developer, or its name in the game files, such as metric_enemykills_1.' }],
        done: (r, p) => `Gave ${spaced(p.title)}. ${arrives(r.online)}`, then,
      },
      {
        title: 'Give a name colour', text: 'Colours their name for some days.', method: 'titles.grant', submit: 'Give', fixed,
        fields: [{ name: 'colour', type: 'select', options: COLOURS }, { name: 'days', type: 'int', label: 'For how many days', value: 7, min: 1, max: 3650 }],
        build: ({ colour, days }) => ({ colour: Number(colour), days }),
        done: (r, p) => `Gave ${colourName(p.colour).toLowerCase()} for ${plural(p.days, 'day')}. ${arrives(r.online)}`, then,
      },
      {
        title: 'Give every title', text: 'All the titles the game has.', method: 'titles.grant', submit: 'Give all', fixed: { ...fixed, title: 'all' },
        done: (r) => `They own ${plural(r.titles.length, 'title')} now.`, then,
      }),
    actions({
      title: 'Take every title', text: 'Leaves them without any.', method: 'titles.grant', submit: 'Take all', danger: true, fixed: { ...fixed, title: 'all', remove: true },
      confirm: { title: `Take every title from ${player.name}?`, text: 'What they earned by playing goes too.', button: 'Take all' },
      done: (r) => `They own ${plural(r.titles.length, 'title')} now.`, then,
    }));
}

const CATEGORIES = { 0: 'Events', 1: 'Quests', 2: 'Club', 3: 'Club guest', 4: 'Tutorial', 5: 'Agency', 6: 'Geodian', 7: 'Crystallogy', 8: 'Daily', 11: 'Small quests' };
const categoryName = (n) => CATEGORIES[n] || `Group ${n}`;

function adventures(player) {
  const fixed = { account: player.id };
  const list = now(player, 'adventures.show', (r, again) => {
    const today = r.today.map((count, i) => [categoryName(i), count]).filter(([, count]) => count);
    return el('div', { class: 'described' },
      table({
        rows: r.held, more: 10, none: 'They hold no adventure now.',
        columns: [
          { title: 'Adventure', value: (a) => words(a.id), main: true }, { title: 'Group', value: (a) => categoryName(a.category) },
          { title: 'Progress', value: (a) => `${number(a.progress)} of ${number(a.count)}` }, { title: 'Ends', value: (a) => when(a.ends, 'never') },
        ],
        buttons: can('adventures.complete') && r.live ? (a) => (a.done ? null : quick({
          title: 'Finish an adventure', label: 'Finish', method: 'adventures.complete', fixed: { ...fixed, id: a.id }, done: () => `Finished ${words(a.id)} for them.`, then: again,
        })) : undefined,
      }),
      r.live ? null : el('p', { class: 'aside' }, 'They are out. An adventure can only be given or finished while they are in a world.'),
      facts([
        ['Followed on screen', r.tracked ? words(r.tracked) : 'none'],
        ['Finished today', today.length ? today.map(([name, count]) => `${name} ${number(count)}`).join(', ') : 'none'],
      ]),
      r.completed.length ? table({
        rows: [...r.completed].sort((a, b) => b[1] - a[1]), more: 5, filter: true,
        columns: [{ title: 'Finished', value: ([id]) => words(id), main: true }, { title: 'When', value: ([, at]) => when(at) }],
      }) : null);
  });
  if (!list && !can('adventures.grant')) return null;
  return section({ title: 'Adventures', text: 'Tasks from quest givers and clubs. Finishing one pays it as playing would.' }, list && list.node,
    player.session ? actions({
      title: 'Give an adventure', text: 'As its quest giver would, if they have room for it.', method: 'adventures.grant', submit: 'Give', fixed,
      fields: [{ name: 'id', label: 'Adventure', names: 'adventure', placeholder: 'adv_geode_gabbro_interact_critter', help: 'Its name in the game files, such as adv_geode_gabbro_interact_critter.' }],
      done: (r, p) => `Gave ${words(p.id)}.`, then: () => list && list.again(),
    }) : null);
}

function story(player) {
  const fixed = { account: player.id };
  const list = now(player, 'goldenthread.show', (r, again) => el('div', { class: 'described' },
    facts([
      ['On this step', r.held ? words(r.held) : r.given ? 'none, the story is done' : 'none, it starts when they first join'],
      ['Steps done', `${number(r.done)} of ${number(r.steps)}`], ['Tutorial', r.tutorial_pending ? 'not finished' : 'finished'],
    ]),
    r.held ? el('div', {}, quick({
      title: 'Finish this step', label: 'Finish this step for them', method: 'goldenthread.set', fixed: { ...fixed, step: r.held }, done: () => `Finished ${words(r.held)}.`, then: again,
    })) : null));
  const then = () => list && list.again();
  if (!list && !can('goldenthread.set')) return null;
  return section({ title: 'Tutorial and story', text: 'The quests that lead a new player through the game, called the golden thread.' }, list && list.node,
    actions({
      title: 'Skip to a later step', text: 'Marks a step and all before it as done, and gives the next one.', method: 'goldenthread.set', submit: 'Skip', fixed,
      fields: [{ name: 'step', label: 'Last step done', names: 'story_step', placeholder: '09', help: 'Its number with two digits, such as 09, or its full name in the game files.' }],
      confirm: (p) => ({ title: `Mark the story done up to ${p.step}?`, text: `${player.name} goes on from the step after it.`, danger: false, button: 'Skip' }),
      done: (r) => (r.held ? `They are on ${words(r.held)} now.` : 'The story is done.'), then,
    }),
    actions({
      title: 'Start the story again', text: 'They get it from the first step in the hub, as a new player does.', method: 'goldenthread.reset', submit: 'Start again', danger: true, fixed,
      confirm: { title: `Start the story again for ${player.name}?`, text: 'They lose the steps they have done.', button: 'Start again' },
      done: () => 'The story starts again.', then,
    }));
}

// ----- daily things ------------------------------------------------------------------------

const GIFT_DAYS = [...Array.from({ length: 7 }, (_, i) => [String(i + 1), `Open the gift of day ${i + 1}`]), ['0', 'Start the seven days again']];

function starBar(player) {
  const fixed = { account: player.id };
  const list = now(player, 'daily.set', (r, again) => el('div', { class: 'described' },
    facts([
      ['Stars today', `${number(r.stars)} of 50`], ['Times filled today', `${number(r.fills)} of 5`], ['The day turns', when(r.day_ends)],
      ['New player gifts', `${number(r.login_days[0])} of 7 opened, ${number(r.login_days[1])} claimed`],
    ]),
    form({
      title: 'Set the Star Bar', method: 'daily.set', submit: 'Set', fixed,
      fields: [
        { name: 'stars', type: 'int', optional: true, min: 0, max: 50, placeholder: `${r.stars} now` },
        { name: 'fills', type: 'int', label: 'Times filled', optional: true, min: 0, max: 5, placeholder: `${r.fills} now` },
        { name: 'login_day', type: 'select', indexed: true, label: 'New player gifts', optional: true, placeholder: 'Leave as they are', options: GIFT_DAYS },
      ],
      build: some, ...saying((d) => `Set. ${arrives(d.online)}`, again),
    }),
    el('div', {}, quick({
      title: 'Start a new day', label: 'Start a new day for them', method: 'daily.set', fixed: { ...fixed, new_day: true }, done: () => 'Their Star Bar starts anew.', then: again,
    }))));
  return list && section({ title: 'Star Bar', text: 'The bar of daily stars, and the gifts a new player opens on their first seven days.' }, list.node);
}

function tomes(player) {
  const fixed = { account: player.id };
  const list = now(player, 'tome.set', (r, again) => el('div', { class: 'described' },
    facts([
      ['Tome on their bar', `${number(r.charge)} charge`], ['Auto-use item', `${number(r.auto)} charge`],
      ['Asleep this week', r.cooling.length ? r.cooling.map((key) => words(key.split('/').pop())).join(', ') : 'none'],
    ]),
    form({
      title: 'Set the charge', method: 'tome.set', submit: 'Set', fixed,
      fields: [
        { name: 'charge', type: 'int', label: 'Tome charge', optional: true, min: 0, max: 100000, placeholder: `${number(r.charge)} now` },
        { name: 'auto', type: 'int', label: 'Auto-use item', optional: true, min: 0, max: 100000, placeholder: `${number(r.auto)} now` },
      ],
      build: some, ...saying((d) => `Set. ${arrives(d.online)}`, again),
    }),
    r.cooling.length ? el('div', {}, quick({
      title: 'Wake the tomes', label: 'Wake the sleeping tomes', method: 'tome.set', fixed: { ...fixed, clear: true }, done: () => 'Their tomes are awake.', then: again,
    })) : null));
  return list && section({ title: 'Tomes', text: 'A tome fills while they play and pays out when it is full. Some then sleep until the week turns.' }, list.node);
}

function rested(player) {
  const list = now(player, 'rested.set', (r, again) => el('div', { class: 'described' },
    facts([
      ['Left', plural(Math.round(r.minutes), 'minute')], ['Extra experience', `${number(r.percent, 1)}%`],
      ['Right now', r.online ? (r.paused ? 'paused where they are' : 'running') : undefined],
    ]),
    form({
      title: 'Set the rested time', method: 'rested.set', submit: 'Set', fixed: { account: player.id },
      fields: [{ name: 'minutes', type: 'int', min: 0, max: 1440, placeholder: `${Math.round(r.minutes)} now` }],
      ...saying((d) => `They have ${plural(Math.round(d.minutes), 'rested minute')} now. ${arrives(d.online)}`, again),
    })));
  return list && section({ title: 'Rested time', text: 'Minutes of extra experience. They do not run in hubs, club worlds and cornerstones.' }, list.node);
}

// ----- garden, crafting and cornerstone ----------------------------------------------------

function garden(player) {
  const list = now(player, 'garden.list', (r, again) => el('div', { class: 'described' },
    r.plants.length ? table({
      rows: r.plants, more: 10, filter: true,
      columns: [
        { title: 'Plant', value: (p) => words(p.plant.split('/').pop()), main: true }, { title: 'State', value: (p) => p.state }, { title: 'How many', value: (p) => number(p.count), end: true },
      ],
    }) : empty('Nothing grows in their cornerstone.'),
    r.standing ? form({
      title: 'Age the garden', method: 'garden.age', submit: 'Age the garden', fixed: { account: player.id },
      fields: [{ name: 'hours', type: 'int', label: 'Hours to skip', value: 24, min: 1, max: 8760 }],
      ...saying((d, p) => `${plural(d.plants, 'plant')} aged by ${plural(p.hours, 'hour')}.`, again),
    }) : el('p', { class: 'aside' }, 'Their cornerstone does not stand in a world now, so this is the saved garden. It can be aged once they place it.')));
  return list && section({ title: 'Garden', text: 'The plants in their cornerstone, the plot each player builds on.' }, list.node);
}

const PROFESSIONS = ['Gardening', 'Gearcrafting', 'Ringcrafting', 'Runecrafting', 'Crystallogy', 'Mysticism', 'MartialArts'].map((name) => [name, spaced(name)]);

function crafting(player) {
  const inner = form({
    title: 'Set the skill', method: 'crafting.skill', submit: 'Set', fixed: { account: player.id },
    fields: [{ name: 'profession', type: 'select', options: PROFESSIONS }, { name: 'skill', type: 'int', min: 0, max: 4294967295 }],
    done: (r) => `${spaced(r.profession)} skill is ${number(r.skill)} now. ${arrives(r.online)}`,
  });
  return inner && section({ title: 'Crafting skill', text: 'The server does not tell the skill they have now.' }, inner);
}

const SLOTS = ['First', 'Second', 'Third', 'Fourth', 'Fifth'];
// One call to the page takes 64 KB.
const FILE_MAX = 63000;

const POCKETS = [['show', 'See which stand now'], ['stand', 'Put them in pockets'], ['close', 'Save them and take them up'], ['enter', 'Take the player into one'], ['leave', 'Take the player out']];

function pockets(player) {
  const slot = (n) => (SLOTS[n] || `slot ${n}`).toLowerCase();
  const inner = form({
    title: 'Other builds', method: 'cornerstone.pocket', submit: 'Do it', fixed: { account: player.id },
    fields: [
      { name: 'action', type: 'select', label: 'What to do', options: POCKETS, value: 'show' },
      { name: 'slot', type: 'select', optional: true, placeholder: 'All their other slots', options: SLOTS.map((name, i) => [String(i), name]) },
    ],
    build: ({ action, slot: n }) => ({ action, ...(n === undefined ? {} : { slot: Number(n) }) }),
    done: (r) => `${r.home === undefined ? 'No slot stands on their plot.' : `The ${slot(r.home)} slot stands on their plot.`} ${r.pockets.length ? `In pockets: ${r.pockets.map(slot).join(', ')}.` : 'None stands in a pocket.'}`,
  });
  return inner && section({ title: 'Pockets', text: 'Their other builds can stand in hidden places of the world their cornerstone is in.' }, inner);
}

function cornerstone(player) {
  const list = actions({
    title: 'Load a build from a file', text: 'Puts it in one of their five slots, for the next time they place it.', method: 'cornerstone.import', submit: 'Load it', fixed: { account: player.id },
    fields: [
      { name: 'file', type: 'file', help: 'A cornerstone file. Its first line says trv-cornerstone/1.' },
      { name: 'slot', type: 'select', optional: true, placeholder: 'The one they use now', options: SLOTS.map((name, i) => [String(i), name]) },
    ],
    build: ({ file, slot }) => {
      if (new Blob([JSON.stringify(file.text)]).size > FILE_MAX) throw new Error('This file is too big. This page can send 63 KB.');
      return { name: file.name, text: file.text, ...(slot === undefined ? {} : { slot: Number(slot) }) };
    },
    confirm: (p) => ({ title: `Load ${p.name} for ${player.name}?`, text: 'It takes the place of what that slot holds. The server refuses while that slot stands in a world.', button: 'Load it' }),
    done: (r) => el('div', { class: 'described' },
      el('p', {}, `Loaded into the ${(SLOTS[r.slot] || `slot ${r.slot}`).toLowerCase()} slot. It is built when they next place it.`),
      facts([
        ['Version', number(r.revision)], ['Cells', number(r.cells)], ['Swapped for a similar block', number(r.stand_ins)], ['Largest change of colour', number(r.farthest_colour)],
        ['Objects', number(r.fixtures)], ['Objects the file did not name', number(r.items_found)],
      ])),
  });
  if (!list) return null;
  // The kit gives a file box no width, and on a small phone it would stick out.
  list.querySelector('[type="file"]').className = 'filter';
  return section({ title: 'Cornerstone' }, list);
}

// ----- counters ----------------------------------------------------------------------------

function counters(player) {
  const fixed = { account: player.id };
  const list = now(player, 'metrics.show', ({ metrics }, again) => table({
    rows: Object.entries(metrics).sort((a, b) => a[0].localeCompare(b[0])), filter: true, more: 15, none: 'Every counter is still at 0.',
    columns: [
      { title: 'Counter', value: ([name]) => spaced(name), main: true }, { title: 'Value', value: ([, value]) => number(value), end: true }, { title: 'Internal name', value: ([name]) => name },
    ],
    buttons: can('metrics.set') ? ([metric, value]) => el('button', { type: 'button', class: 'quiet', onclick: () => ask({
      title: `Change ${spaced(metric).toLowerCase()}`, text: `${player.name} has ${number(value)} now.`, method: 'metrics.set', submit: 'Change', fixed: { ...fixed, metric },
      fields: [{ name: 'value', type: 'int', label: 'New value', value, min: 0 }], done: (r, p) => `${spaced(metric)} is ${number(p.value)} now.`, then: again,
    }) }, 'Change') : undefined,
  }));
  return section({ title: 'Counters', text: 'What the game counts for this player. Badges go by these. Those still at 0 are not listed.' }, list && list.node,
    actions({
      title: 'Set another counter', text: 'One that is not in the list yet.', method: 'metrics.set', submit: 'Set', fixed,
      fields: [
        { name: 'metric', label: 'Counter', names: 'counter', placeholder: 'BoxesOpened', help: 'Its name in the game files, such as BoxesOpened, or DragonSouls4 for the souls of dragon 4.' },
        { name: 'value', type: 'int', min: 0 },
      ],
      done: (r, p) => `${spaced(p.metric)} is ${number(p.value)} now.`, then: () => list && list.again(),
    }));
}

// ----- the section -------------------------------------------------------------------------

function tomesAndRest(player) {
  const parts = [tomes(player), rested(player)].filter(Boolean);
  return parts.length ? columns(...parts) : null;
}

const GROUPS = [
  ['levels', 'Levels', [mastery, trees], ['xp.grant', 'progression.show']],
  ['goals', 'Goals', [badges, titles, adventures, story], ['badges.list', 'titles.list', 'adventures.show', 'goldenthread.show']],
  ['daily', 'Daily', [starBar, tomesAndRest], ['daily.set', 'tome.set', 'rested.set']],
  ['garden', 'Garden and crafting', [garden, crafting, cornerstone, pockets], ['garden.list', 'crafting.skill', 'cornerstone.import', 'cornerstone.pocket']],
  ['counters', 'Counters', [counters], ['metrics.show']],
];
// The group last looked at, so that going from player to player keeps it.
let group = 'levels';

export function progressSection(player) {
  const mine = GROUPS.filter(([, , , needs]) => needs.some(can));
  if (!mine.length) return empty('This page may not see a player\'s progress.');
  const holder = el('div', { class: 'page' });
  const buttons = new Map(mine.map(([key, label]) => [key, el('button', { type: 'button', onclick: () => show(key) }, label)]));
  const show = (key) => {
    const [found, , parts] = mine.find(([one]) => one === key) || mine[0];
    group = found;
    buttons.forEach((button, one) => {
      button.className = one === found ? 'main' : 'quiet';
      button.setAttribute('aria-pressed', String(one === found));
    });
    holder.replaceChildren(...parts.map((part) => part(player)).filter(Boolean));
  };
  show(group);
  return el('div', { class: 'page' }, el('div', { class: 'title-actions', role: 'group', 'aria-label': 'Parts of their progress' }, [...buttons.values()]), holder);
}

export const routes = {};

const place = (title, extra, method) => ({ title, words: extra, method, href: '#/players/to/progress', where: 'On a player\'s Progress page' });
export const places = [
  place('Give class experience', 'xp exp grant class level up', 'xp.grant'),
  place('Set a class level', 'level up class paragon', 'level.set'),
  place('Set a subclass', 'second class', 'subclass.set'),
  place('Give mastery points', 'mastery xp grant geode battle', 'mastery.grant'),
  place('Set a mastery level', 'mastery rank geode battle', 'mastery.set'),
  place('See a player\'s Star Chart', 'progression tree stars nodes', 'progression.show'),
  place('Give a star of the Star Chart', 'progression unlock upgrade clear node tree', 'progression.set'),
  place('See a player\'s badges', 'achievements tiers', 'badges.list'),
  place('Give a badge tier', 'achievement pay bronze silver', 'badges.grant'),
  place('See a player\'s titles', 'name colour color prefix suffix', 'titles.list'),
  place('Give or take a title or name colour', 'color name prefix suffix grant remove', 'titles.grant'),
  place('See a player\'s adventures', 'quests tasks missions', 'adventures.show'),
  place('Give an adventure', 'quest task mission grant start', 'adventures.grant'),
  place('Finish an adventure', 'quest complete task mission', 'adventures.complete'),
  place('See how far a player is in the story', 'golden thread tutorial quest stuck', 'goldenthread.show'),
  place('Skip a story step', 'golden thread tutorial quest stuck finish', 'goldenthread.set'),
  place('Start the story again', 'golden thread tutorial reset', 'goldenthread.reset'),
  place('Star Bar and new player gifts', 'daily stars login bonus day', 'daily.set'),
  place('Tome charge', 'tomes wake sleeping week', 'tome.set'),
  place('Rested time', 'rested bonus experience xp minutes', 'rested.set'),
  place('See a player\'s garden', 'plants growing cornerstone', 'garden.list'),
  place('Age a garden', 'grow plants faster skip time', 'garden.age'),
  place('Set a crafting skill', 'profession gardening ringcrafting gearcrafting', 'crafting.skill'),
  place('Load a cornerstone from a file', 'import build plot blueprint', 'cornerstone.import'),
  place('Show a player\'s other cornerstones', 'pocket slot build hidden', 'cornerstone.pocket'),
  place('See a player\'s counters', 'metrics statistics stats kills boxes', 'metrics.show'),
  place('Change a counter', 'metric statistic stats kills boxes set', 'metrics.set'),
];
