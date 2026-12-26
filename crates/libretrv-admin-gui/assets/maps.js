// The live map of one world and the public links to it.
import { actions, can, el, empty, link, load, nameOf, notice, quick, read, secret, section, table, when } from './ui.js';
import { placeText, tally, worldMap } from './worldmap.js';

const EVERY = 4000;

function live(world, first) {
  const map = worldMap();
  const say = el('div', { role: 'status' });
  const who = el('div');
  const dungeons = el('div');
  let { ground } = first;
  let drawn = first.ground_id;
  const show = (now) => {
    const { spawn, mapped } = now;
    map.show({ ground, spawn, mapped, dungeons: now.dungeons, players: now.players });
    who.replaceChildren(table({
      rows: now.players, none: 'Nobody is here.',
      columns: [
        { title: 'Player', main: true, value: (p) => link(`#/players/${p.account}`, p.name || nameOf(p.account)) },
        { title: 'Is at', value: (p) => placeText([p.at[0], p.at[2]]) },
        { title: 'Height', end: true, value: (p) => String(p.at[1]) },
        { title: 'On public links', value: (p) => (p.public ? 'shown' : 'only counted') },
      ],
    }));
    dungeons.replaceChildren(now.dungeons.length ? el('ul', { class: 'tally' }, tally(now.dungeons).map((parts) => el('li', {}, parts))) : empty('None are known here.'));
  };
  const look = async () => {
    if (!map.node.isConnected) return;
    if (!document.hidden) {
      try {
        let now = await read('world.map', { world, places_only: true });
        if (now.ground_id !== drawn) {
          now = await read('world.map', { world });
          ({ ground, ground_id: drawn } = now);
        }
        show(now);
        say.replaceChildren();
      } catch (error) {
        say.replaceChildren(notice('refused', `${error.message} The map shows what it was before.`));
      }
    }
    setTimeout(look, EVERY);
  };
  show(first);
  setTimeout(look, EVERY);
  return el('div', { class: 'page' }, say, map.node, section({ title: 'Players' }, who), section({ title: 'Dungeons' }, dungeons));
}

function links(world) {
  const list = el('div');
  const draw = (got) => {
    const here = got.links.filter((one) => one.world === world.id);
    list.replaceChildren(table({
      rows: here, none: 'No link works now.',
      columns: [
        { title: 'Link', main: true, value: (l) => secret(l.url, 'Anyone with it sees the map.') },
        { title: 'Ends', value: (l) => when(l.ends) },
        { title: 'Made by', value: (l) => l.by },
      ],
      buttons: (l) => [quick({ title: 'End it now', method: 'world.map_end', fixed: { id: l.id }, done: () => 'The link has ended.', then: draw })],
    }));
  };
  list.append(load(() => read('world.map_links'), draw));
  return section({ title: 'Public links', text: 'Who has a link sees this map without signing in. Players who did not agree to it on their account page are only counted there.' },
    list,
    actions({
      title: 'Make a link', method: 'world.map_link', submit: 'Make it', text: 'For a stream or an event. It works until it ends, you end it, or the world closes.', fixed: { world: world.id },
      fields: [{ name: 'hours', label: 'Hours it works', type: 'int', value: 6, min: 1, max: 168 }],
      done: () => 'The link is made.', then: draw,
    }));
}

export function mapPart({ world }) {
  return el('div', { class: 'page' },
    load(() => read('world.map', { world: world.id }), (first) => live(world.id, first), { lines: 8 }),
    can('world.map_links') ? links(world) : null);
}
