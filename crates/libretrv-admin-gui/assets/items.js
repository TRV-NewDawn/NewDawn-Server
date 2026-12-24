// A player's items: what they carry, gifts waiting for them and what they collected.
import {
  META, action, actions, can, el, empty, facts, field, number, plural, quick, read, section, table, tag, toast, when, words,
} from './ui.js';
import {
  actionOf, ask, gearSpec, gemSpec, giftSpec, itemName, itemNode, itemSpec, live, moneySpec, nameItems, productSpec, readySpec, saying, takeMoneySpec,
} from './give.js';

// ----- what they carry ---------------------------------------------------------------------

const CONTAINERS = {
  build: 'Building blocks', class: 'Worn gear', currency: 'Currencies', geode: 'Geode bag', discovery: 'Discovery bag', modules: 'Geode modules',
  gems: 'Socketed gems', deleted: 'Thrown away last',
};
const containerName = (key) => CONTAINERS[key] || words(key.replace(/^chest(\d)$/, 'personal chest $1'));

function removeSlot(player, row, again) {
  const name = itemName(row.prefab);
  ask({
    title: `Remove ${name}?`, method: 'inventory.remove', submit: 'Remove',
    text: `${player.name} has ${number(row.count)} in this slot. What you remove is gone for good.`,
    fixed: { account: player.id, container: row.container, slot: row.slot },
    fields: row.count > 1 ? [{ name: 'count', type: 'int', label: 'How many', optional: true, min: 1, max: row.count, placeholder: `All ${number(row.count)}` }] : [],
    done: (r, p) => `Removed ${number(p.count ?? row.count)} ${name}.`,
    then: again,
  });
}

function carried(player) {
  let shown = 'bag';
  let typed = '';
  const get = () => read('inventory.list', { account: player.id });

  // Things move while a player is in, so the slot is read again before it is touched.
  const remove = async (row, again) => {
    try {
      const { slots } = await get();
      const now = slots.find((s) => s.container === row.container && s.slot === row.slot);
      if (now && now.prefab === row.prefab) { removeSlot(player, now, again); return; }
      toast('That slot holds something else now.', 'refused');
    } catch (error) {
      toast(error.message, 'refused');
    }
    again();
  };

  const draw = ({ slots }, again) => {
    const held = slots.filter((s) => s.prefab && s.count);
    if (!held.length) return empty(`${player.name} carries nothing yet.`);
    const groups = META.containers.map((key) => [key, held.filter((s) => s.container === key)]).filter(([, list]) => list.length);
    if (shown && !groups.some(([key]) => key === shown)) shown = groups[0][0];
    const body = el('div', { class: 'described' });
    const fits = (s) => `${itemName(s.prefab)} ${s.prefab}`.toLowerCase().includes(typed);
    const show = () => {
      const found = groups.map(([key, list]) => [key, typed ? list.filter(fits) : list]).filter(([key, list]) => list.length && (typed || !shown || key === shown));
      body.replaceChildren(...(found.length ? found.map(([key, list]) => el('div', { class: 'described-part' },
        el('h3', {}, `${containerName(key)}, ${plural(list.length, 'slot')}`),
        table({
          rows: list, more: 10,
          columns: [
            { title: 'Item', value: (s) => itemNode(s.prefab), main: true },
            { title: 'Count', value: (s) => number(s.count), end: true },
            { title: 'Slot', value: (s) => number(s.slot), end: true },
            { title: 'Path', value: (s) => s.prefab },
          ],
          buttons: can('inventory.remove') ? (s) => el('button', { type: 'button', class: 'quiet', onclick: () => remove(s, again) }, 'Remove') : undefined,
        }))) : [empty(`They carry nothing called "${typed}".`)]));
    };
    const where = field({
      name: 'where', type: 'select', label: 'Show', value: shown, onchange: (value) => { shown = value; show(); },
      options: [['', `Everything (${held.length})`], ...groups.map(([key, list]) => [key, `${containerName(key)} (${list.length})`])],
    });
    const search = field({ name: 'search', label: 'Find in all of it', placeholder: 'Part of a name', value: typed });
    search.node.addEventListener('input', (event) => { typed = event.target.value.trim().toLowerCase(); show(); });
    show();
    nameItems(body, held.map((s) => s.prefab));
    return el('div', { class: 'described' }, el('div', { class: 'form' }, where.node, search.node), body);
  };
  return live(get, draw, { lines: 6 });
}

// ----- gifts in Claims ---------------------------------------------------------------------

const CLAIM_STATES = { unclaimed: ['waiting', 'wait'], claimed: ['claimed', 'quiet'], expired: ['ran out', 'quiet'] };

function claims(player) {
  return live(() => read('claims.list', { account: player.id }), (r) => table({
    rows: [...r.claims].sort((a, b) => (b.state === 'unclaimed') - (a.state === 'unclaimed') || b.given_at - a.given_at),
    more: 10, filter: true, none: 'Gifts and rewards that wait to be claimed would be here.',
    columns: [
      { title: 'Gift', value: (c) => (c.key === 'ad-hoc' ? 'One-off gift' : words(c.key)), main: true },
      { title: 'State', value: (c) => { const [text, tone] = CLAIM_STATES[c.state] || [words(c.state), 'quiet']; return el('span', {}, tag(text, tone)); } },
      { title: 'Given', value: (c) => when(c.given_at) },
      { title: 'Runs out', value: (c) => when(c.expires_at, 'never') },
      { title: 'Seen', value: (c) => (c.seen ? 'yes' : 'not yet') },
    ],
  }));
}

// ----- collections -------------------------------------------------------------------------

const KINDS = {
  ally: ['ally', 'allies'], magrider: ['mag rider', 'mag riders'], wings: ['pair of wings', 'wings'], fish: ['fish', 'fish'],
  geode_companion: ['Geode companion', 'Geode companions'],
};
const kindNames = (kind) => KINDS[kind] || [kind.replace(/_/g, ' '), `${kind.replace(/_/g, ' ')}s`];
// What a collectable is called where it has no path.
function collections(player) {
  let open = null;
  const strength = (r) => [['Power rank', r.power_rank === undefined ? undefined : number(r.power_rank)], ['Light', r.light === undefined ? undefined : number(r.light)]];

  const all = (r, again) => {
    const unlocked = r.mode === 'all';
    return el('div', { class: 'described' },
      facts([...strength(r), ['For testing', unlocked ? tag('all unlocked', 'wait') : 'off']]),
      table({
        rows: r.kinds,
        columns: [
          { title: 'Kind', value: (k) => words(kindNames(k.kind)[1]), main: true },
          { title: 'Owned', value: (k) => `${number(k.owned)} of ${number(k.total)}`, end: true },
          unlocked ? { title: 'Their own', value: (k) => (k.kind === 'recipe' ? number(k.owned) : number((k.earned || []).length)), end: true } : null,
        ].filter(Boolean),
        open: (k) => () => { open = k.kind; again(); },
      }),
      el('div', {}, quick({
        title: 'Every collectable', method: 'account.collections', fixed: { account: player.id, mode: unlocked ? 'earned' : 'all' },
        label: unlocked ? 'Lock the test collectables again' : 'Unlock every collectable for testing',
        confirm: unlocked ? undefined : {
          title: `Unlock every collectable for ${player.name}?`, danger: false, button: 'Unlock them',
          text: 'They have every mount, ally, style and the rest until you lock them again. Recipes and badges earned by playing stay as they are, and what they own is kept.',
        },
        done: () => (unlocked ? 'They have what they own again.' : 'Every collectable is unlocked.'), then: again,
      })));
  };

  const one = (r, again) => {
    const held = r.kinds.find((k) => k.kind === open);
    const [single, many] = kindNames(open);
    const recipe = open === 'recipe';
    const change = (verb) => (r) => (r.changed.length ? `${verb} ${plural(r.changed.length, single, many)}.` : 'That changed nothing.');
    const rows = [...(held.earned || []), ...(held.unlocked || []).map((key) => ({ key, default: false }))];
    const prefabOf = (key) => (recipe && !/^recipes?\//.test(key) ? `recipes/${key}` : key);
    const fixed = { account: player.id, kind: open };
    const body = el('div', { class: 'described' },
      el('div', {}, el('button', { type: 'button', class: 'quiet', onclick: () => { open = null; again(); } }, 'Back to every kind')),
      el('h3', {}, `${words(many)}, ${number(held.owned)} of ${number(held.total)}`),
      recipe ? el('p', { class: 'aside' }, 'Listed are the ones they unlocked. Everyone knows the rest from the start.') : null,
      table({
        rows, more: 10, filter: true, none: `They have no ${many} of their own yet.`,
        columns: [
          { title: words(single), value: (k) => itemNode(k.key), main: true },
          { title: 'Path', value: (k) => k.key },
          { title: 'How', value: (k) => (k.default ? 'From the start' : 'Earned or given') },
        ],
        buttons: can('collection.remove') ? (k) => (k.default ? null : quick({
          title: 'Take a collectable', label: 'Take', method: 'collection.remove', fixed: { ...fixed, prefab: prefabOf(k.key) },
          confirm: { title: `Take ${itemName(k.key)} from ${player.name}?`, text: 'It leaves their collection. You can give it back here.', button: 'Take' },
          done: () => `Took ${itemName(k.key)}.`, then: again,
        })) : undefined,
      }),
      actions(
        {
          title: `Give one ${single}`, text: `Adds one of the ${number(held.total)} to their collection.`, method: 'collection.grant', submit: 'Give', fixed,
          fields: [{ name: 'prefab', label: words(single), names: 'collectable', within: open, placeholder: 'Type part of its name or path' }],
          ...saying(change('Gave'), again),
        },
        {
          title: `Give every ${single}`, text: `They own all ${number(held.total)} after this.`, method: 'collection.grant', submit: 'Give all', fixed,
          confirm: { title: `Give ${player.name} every ${single}?`, text: `They own ${number(recipe ? held.owned : rows.length)} of ${number(held.total)} themselves now.`, danger: false, button: 'Give all' },
          ...saying(change('Gave'), again),
        }),
      actions({
        title: `Take every ${single}`, text: 'Leaves only what everyone has from the start.', method: 'collection.remove', submit: 'Take all', fixed,
        confirm: { title: `Take every ${single} from ${player.name}?`, text: 'All they earned or were given of this kind is gone.', button: 'Take all' },
        ...saying(change('Took'), again),
      }));
    nameItems(body, rows.map((k) => k.key));
    return body;
  };

  return live(() => read('collection.list', { account: player.id }), (r, again) => (open ? one : all)(r, again), { lines: 6 });
}

// ----- the section -------------------------------------------------------------------------

export function itemsSection(player) {
  const bag = can('inventory.list') ? carried(player) : null;
  const gifts = can('claims.list') ? claims(player) : null;
  const owned = can('collection.list') ? collections(player) : null;
  const after = (...parts) => () => parts.filter(Boolean).forEach((part) => part.again());
  const give = [
    actionOf(itemSpec({ player, then: after(bag) })), actionOf(gearSpec({ player, then: after(bag) })), actionOf(gemSpec({ player, then: after(bag) })),
    action(moneySpec({ player })), action(productSpec({ player, then: after(bag, owned) })),
  ].filter(Boolean);
  return el('div', { class: 'page' },
    bag ? section({ title: 'What they carry' }, bag.node) : null,
    give.length ? section({ title: 'Give them something', text: can('wallet.grant') ? 'The server does not tell how many credits or cubits they have now.' : undefined }, actions(give)) : null,
    gifts ? section({ title: 'Gifts in Claims', text: 'The Claims window in the game holds gifts and rewards until the player takes them.' }, gifts.node,
      actions(giftSpec({ player, then: after(gifts) }), readySpec({ player, then: after(gifts) }))) : null,
    owned ? section({ title: 'Collections', text: 'Mounts, allies, styles and the rest they own. Open a kind to give or take one.' }, owned.node) : null,
    actions(takeMoneySpec({ player })));
}

export const routes = {};

const where = 'On a player\'s Items page';
export const places = [
  { title: 'See what a player carries', words: 'inventory bag chest items slots gems worn', href: '#/players/to/items', method: 'inventory.list', where },
  { title: 'Remove an item from a player', words: 'inventory delete take away slot confiscate', href: '#/players/to/items', method: 'inventory.remove', where },
  { title: 'See a player\'s waiting gifts', words: 'claims window rewards unclaimed', href: '#/players/to/items', method: 'claims.list', where },
  { title: 'See a player\'s collections', words: 'mounts allies wings styles costumes recipes badges owned', href: '#/players/to/items', method: 'collection.list', where },
  { title: 'Give a collectable', words: 'grant unlock mount ally pet wings style costume recipe', href: '#/players/to/items', method: 'collection.grant', where },
  { title: 'Take a collectable', words: 'remove lock mount ally pet wings style costume recipe', href: '#/players/to/items', method: 'collection.remove', where },
  { title: 'Unlock every collectable for testing', words: 'all collections switch test', href: '#/players/to/items', method: 'account.collections', where },
  { title: 'Take credits or cubits', words: 'wallet money remove refund', href: '#/players/to/items', method: 'wallet.grant', where },
];
