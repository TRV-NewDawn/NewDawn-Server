import { fill, formOf, placeText, tally, worldMap } from './worldmap.js';

const byId = (id) => document.getElementById(id);
const line = (...parts) => {
  const item = document.createElement('li');
  item.append(...parts);
  return item;
};
const list = (holder, items, none) => {
  const shown = document.createElement(items.length ? 'ul' : 'p');
  shown.append(...(items.length ? items : [none]));
  holder.replaceChildren(shown);
};

const words = JSON.parse(document.querySelector('main').dataset.words);
const map = worldMap(words);
byId('map').append(map.node);
const say = (text) => { if (byId('state').textContent !== text) byId('state').textContent = text; };

function listen() {
  const stream = new EventSource(document.querySelector('main').dataset.live);
  const told = (name, then) => stream.addEventListener(name, (event) => {
    say(words.live);
    then(JSON.parse(event.data));
  });
  const over = () => {
    stream.close();
    say(words.over);
    map.show({ players: [], dungeons: [] });
    list(byId('players'), [], words.not_known);
    list(byId('dungeons'), [], words.not_known);
    setTimeout(listen, 60000);
  };
  told('ground', (ground) => map.show(ground));
  told('dungeons', (dungeons) => {
    map.show({ dungeons });
    list(byId('dungeons'), tally(dungeons, words).map((parts) => line(...parts)), words.no_dungeons);
  });
  told('players', ({ players, others }) => {
    map.show({ players });
    const items = players.map(({ name, at }) => {
      const place = document.createElement('span');
      place.textContent = placeText(at);
      return line(name, place);
    });
    if (others) items.push(line(fill(formOf(items.length ? words.more_others : words.others, others), { count: others })));
    list(byId('players'), items, words.nobody);
  });
  stream.addEventListener('end', over);
  stream.addEventListener('error', () => {
    if (stream.readyState === EventSource.CLOSED) over();
    else say(words.lost);
  });
}
listen();
