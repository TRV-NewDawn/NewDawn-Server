// The map of a world as an SVG: its biomes, dungeons and players. The admin page and the public page both draw with it.
const NS = 'http://www.w3.org/2000/svg';
const COLOURS = [
  ['highlands', '#86b36f'], ['peaceful', '#b5ca76'], ['undead', '#8a8496'], ['fae', '#ad8ac6'], ['frontier', '#d8b374'], ['tundra', '#c3dbe3'],
  ['candy', '#e8a5c0'], ['dragon', '#cc7654'], ['radiant', '#e6d683'], ['dino', '#5c9a6a'], ['giantlands', '#b8967a'], ['isle', '#6cbfb4'], ['pirate', '#6cbfb4'],
  ['spires', '#7f82bd'], ['neon', '#5f93b0'], ['lava', '#d98a4a'], ['shadow', '#77708c'], ['ocean', '#7fabc2'], ['regret', '#6b8fa8'], ['sea', '#7fabc2'],
];
const INK = '#0d1230';
const PAPER = '#fcfbff';
const LAMP = '#ffc526';
// What a map says, unless a page gives its own: a `|` parts the forms for one and for more.
const WORDS = {
  lairs: '{count} lair|{count} lairs',
  recipes: '{count} recipe dungeon|{count} recipe dungeons',
  crowds: '{count} crowd dungeon|{count} crowd dungeons',
  outposts: '{count} outpost|{count} outposts',
  large: '{count} large dungeon|{count} large dungeons',
  ships: '{count} ship|{count} ships',
  places: '{count} other place|{count} other places',
  lair: 'Lair',
  recipe: 'Recipe dungeon',
  crowd: 'Crowd dungeon',
  outpost: 'Outpost',
  dungeon: 'Large dungeon',
  ship: 'Ship',
  prop: 'Other place',
  tally: '{places}, {done} cleared',
  cleared: '{place}, cleared, {at}',
  not_cleared: '{place}, not cleared, {at}',
  no_biome: 'A biome without a known name',
  other_land: 'Other land',
  arrive: 'Where players arrive',
  no_name: 'No name yet',
  says: 'Map with {dungeons} dungeons, {cleared} of them cleared, and {players} named players',
  legend: 'A filled mark is a dungeon still to clear, an empty one is cleared. The cross is where players arrive. The world goes on past the edge.',
  no_land: 'The server does not know the land of this world, so only the players and the place where they arrive are shown.',
  further: 'One dungeon is further out.|{count} dungeons are further out.',
  away: 'A player at the edge is further out.|{count} players at the edge are further out.',
};
// [one, several, the corners of its mark]: the first two are names of the words
const KINDS = {
  lair: ['lair', 'lairs', 3], recipe: ['recipe', 'recipes', 4], crowd: ['crowd', 'crowds', 5],
  outpost: ['outpost', 'outposts', 6], dungeon: ['dungeon', 'large', 8], ship: ['ship', 'ships', 4], prop: ['prop', 'places', 4],
};

export const fill = (text, values) => text.replace(/\{(\w+)\}/g, (_, name) => values[name]);

// The form of `text` for `n` of the ones that | parts.
export function formOf(text, n) {
  const forms = text.split('|');
  const at = { one: 0, few: 1 }[new Intl.PluralRules(document.documentElement.lang || 'en').select(n)];
  return forms[at ?? forms.length - 1] ?? forms.at(-1);
}

function draw(tag, attrs, ...children) {
  const node = document.createElementNS(NS, tag);
  for (const [name, value] of Object.entries(attrs)) node.setAttribute(name, value);
  node.append(...children);
  return node;
}

function html(tag, className, ...children) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  node.append(...children);
  return node;
}

const colourOf = (key) => (COLOURS.find(([word]) => key.includes(word)) || [])[1] || '#a5a99f';
const kindOf = (kind) => KINDS[kind] || KINDS.prop;
export const placeText = ([x, z]) => `x ${x}, z ${z}`;

function corners(count, x, y, r) {
  return Array.from({ length: count }, (_, i) => {
    const turn = (i / count) * 2 * Math.PI - Math.PI / 2;
    return `${(x + r * Math.cos(turn)).toFixed(1)},${(y + r * Math.sin(turn)).toFixed(1)}`;
  }).join(' ');
}

const mark = (dungeon, x, y, r) => draw('polygon', {
  points: corners(kindOf(dungeon.kind)[2], x, y, r), fill: dungeon.cleared ? PAPER : INK, stroke: dungeon.cleared ? INK : PAPER, 'stroke-width': 1.5,
});

const sample = (...marks) => draw('svg', { viewBox: '0 0 16 16', width: 16, height: 16, 'aria-hidden': 'true' }, ...marks);

// How many of each kind of dungeon there are, and how many of those are cleared.
export function tally(dungeons, words = WORDS) {
  const kinds = new Map();
  for (const { kind, cleared } of dungeons) {
    const [all, done] = kinds.get(kind) || [0, 0];
    kinds.set(kind, [all + 1, done + (cleared ? 1 : 0)]);
  }
  return [...kinds].map(([kind, [all, done]]) => {
    const places = fill(formOf(words[kindOf(kind)[1]], all), { count: all });
    return [sample(mark({ kind }, 8, 8, 6)), fill(words.tally, { places, done })];
  });
}

// `node` to put in the page; each `show` replaces what it is given and keeps the rest.
export function worldMap(words = WORDS) {
  const land = draw('g', { 'shape-rendering': 'crispEdges' });
  const over = draw('g', {});
  const picture = draw('svg', { role: 'img', class: 'worldmap-picture' }, land, over);
  const legend = html('ul', 'worldmap-legend');
  const note = html('p', 'aside');
  const node = html('div', 'worldmap', picture, legend, note);
  const now = { ground: null, mapped: false, spawn: [0, 0], dungeons: [], players: [] };
  let drawnGround;
  let wide = 0;

  // The least x and z shown and the blocks across.
  function frame() {
    if (now.ground) return [...now.ground.from, now.ground.cell * now.ground.across];
    let reach = 64;
    const far = Math.max(0, ...now.players.map(({ at }) => Math.max(Math.abs(at[0] - now.spawn[0]), Math.abs(at[at.length - 1] - now.spawn[1]))));
    while (reach < far * 1.1 && reach < 1e9) reach *= 2;
    return [now.spawn[0] - reach, now.spawn[1] - reach, reach * 2];
  }

  function drawLand() {
    if (drawnGround === now.ground) return;
    drawnGround = now.ground;
    const { ground } = now;
    legend.replaceChildren();
    land.replaceChildren();
    if (!ground) return;
    const paths = ground.biomes.map(() => []);
    ground.rows.forEach((row, y) => {
      let x = 0;
      for (const [biome, cells] of row) {
        paths[biome].push(`M${x} ${y}h${cells}v1h-${cells}z`);
        x += cells;
      }
    });
    const named = new Map();
    ground.biomes.forEach(({ key, name }, i) => {
      if (key === 'none' || !paths[i].length) return;
      const colour = colourOf(key);
      land.append(draw('path', { d: paths[i].join(''), fill: colour }, draw('title', {}, name || words.no_biome)));
      named.set(name || words.other_land, colour);
    });
    for (const [name, colour] of named) {
      legend.append(html('li', '', sample(draw('rect', { x: 1, y: 1, width: 14, height: 14, rx: 2, fill: colour, stroke: INK, 'stroke-opacity': 0.4 })), name));
    }
  }

  function redraw() {
    drawLand();
    if (!wide) return;
    const [left, top, across] = frame();
    const scale = wide / across;
    picture.setAttribute('viewBox', `0 0 ${wide} ${wide}`);
    if (now.ground) land.setAttribute('transform', `scale(${wide / now.ground.across})`);
    const small = wide < 520;
    const [sx, sz] = [(now.spawn[0] - left) * scale, (now.spawn[1] - top) * scale];
    const marks = [draw('g', {},
      draw('title', {}, words.arrive),
      draw('path', { d: `M${sx - 7} ${sz}h14M${sx} ${sz - 7}v14`, stroke: PAPER, 'stroke-width': 5, 'stroke-linecap': 'round' }),
      draw('path', { d: `M${sx - 7} ${sz}h14M${sx} ${sz - 7}v14`, stroke: INK, 'stroke-width': 2, 'stroke-linecap': 'round' }))];
    const outside = (at) => at < 0 || at > wide;
    let further = 0;
    for (const dungeon of now.dungeons) {
      const [x, y] = [(dungeon.at[0] - left) * scale, (dungeon.at[1] - top) * scale];
      if (outside(x) || outside(y)) {
        further += 1;
        continue;
      }
      const shape = mark(dungeon, x, y, small ? 4.5 : 6.5);
      shape.append(draw('title', {}, fill(dungeon.cleared ? words.cleared : words.not_cleared, { place: words[kindOf(dungeon.kind)[0]], at: placeText(dungeon.at) })));
      marks.push(shape);
    }
    const edge = (at) => Math.min(wide - 8, Math.max(8, at));
    let away = 0;
    for (const player of now.players) {
      const at = [player.at[0], player.at[player.at.length - 1]];
      const [x, y] = [(at[0] - left) * scale, (at[1] - top) * scale];
      const off = outside(x) || outside(y);
      if (off) away += 1;
      const [px, py] = [edge(x), edge(y)];
      const end = px > wide * 0.7;
      marks.push(draw('g', off ? { opacity: 0.75 } : {},
        draw('circle', { cx: px, cy: py, r: small ? 5.5 : 7, fill: LAMP, stroke: INK, 'stroke-width': 2, ...(off ? { 'stroke-dasharray': '3 2' } : {}) }),
        draw('text', {
          x: px + (end ? -11 : 11), y: py + 4, 'text-anchor': end ? 'end' : 'start', fill: INK, stroke: PAPER, 'stroke-width': 3.5, 'stroke-linejoin': 'round',
          'paint-order': 'stroke', 'font-size': small ? 12 : 14, 'font-weight': 650,
        }, player.name || words.no_name),
        draw('title', {}, `${player.name || words.no_name}, ${placeText(at)}`)));
    }
    over.replaceChildren(...marks);
    const cleared = now.dungeons.filter((d) => d.cleared).length;
    picture.setAttribute('aria-label', fill(words.says, { dungeons: now.dungeons.length, cleared, players: now.players.length }));
    note.replaceChildren([
      now.mapped ? words.legend : words.no_land,
      further ? fill(formOf(words.further, further), { count: further }) : '',
      away ? fill(formOf(words.away, away), { count: away }) : '',
    ].filter(Boolean).join(' '));
  }

  new ResizeObserver(([entry]) => {
    const width = Math.round(entry.contentRect.width);
    if (width === wide) return;
    wide = width;
    redraw();
  }).observe(picture);

  return {
    node,
    show(what) {
      Object.assign(now, what);
      redraw();
    },
  };
}
