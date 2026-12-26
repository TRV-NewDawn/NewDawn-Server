import { placeText, tally, worldMap } from './worldmap.js';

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

const map = worldMap();
byId('map').append(map.node);
const say = (text) => { if (byId('state').textContent !== text) byId('state').textContent = text; };

function listen() {
  const stream = new EventSource(document.querySelector('main').dataset.live);
  const told = (name, then) => stream.addEventListener(name, (event) => {
    say('It shows the world as it is now.');
    then(JSON.parse(event.data));
  });
  const over = () => {
    stream.close();
    say('The map is not there now: its link ended, or the world is closed.');
    map.show({ players: [], dungeons: [] });
    list(byId('players'), [], 'Not known now.');
    list(byId('dungeons'), [], 'Not known now.');
    setTimeout(listen, 60000);
  };
  told('ground', (ground) => map.show(ground));
  told('dungeons', (dungeons) => {
    map.show({ dungeons });
    list(byId('dungeons'), tally(dungeons).map((parts) => line(...parts)), 'None are known here.');
  });
  told('players', ({ players, others }) => {
    map.show({ players });
    const items = players.map(({ name, at }) => {
      const place = document.createElement('span');
      place.textContent = placeText(at);
      return line(name, place);
    });
    if (others) items.push(line(`${others} ${items.length ? 'more ' : ''}${others === 1 ? 'player does' : 'players do'} not show where they are`));
    list(byId('players'), items, 'Nobody is here.');
  });
  stream.addEventListener('end', over);
  stream.addEventListener('error', () => {
    if (stream.readyState === EventSource.CLOSED) over();
    else say('The connection was lost. Trying again.');
  });
}
listen();
