// The map of what players have in common, drawn as SVG, with the same as a table.
import { can, el, go, link, load, notice, number, people, plural, read, section, table, tag } from './ui.js';
import { svg } from './chart.js';
import { areaPage, playerLinkOf, playerName } from './players.js';

const WIDE = 900;
const HIGH = 560;
const EDGE = 60;
const KINDS = {
  pc: { key: 3, title: 'Same PC', says: (l) => `played on ${plural(l.count, 'shared PC')}` },
  address: { key: 0, title: 'Same address', says: (l) => `logged in from ${plural(l.count, 'shared address', 'shared addresses')}` },
  invite: { key: 1, title: 'Invite', says: () => 'invited them' },
  gifts: { key: 2, title: 'One-sided trades', says: (l) => `gave them something for nothing in ${plural(l.count, 'trade')}` },
};

// What both did, so that it has no arrow.
const BOTH = ['pc', 'address'];

// Where each account goes: all push each other away and links pull. It starts from a ring, so the same map is
// drawn the same way each time.
function layout(ids, links) {
  const at = new Map(ids.map((id, i) => {
    const turn = i * 2.39996;
    const far = 14 * Math.sqrt(i + 0.5);
    return [id, { x: far * Math.cos(turn), y: far * Math.sin(turn), dx: 0, dy: 0 }];
  }));
  const spots = [...at.values()];
  const rounds = 300;
  for (let round = 0; round < rounds; round += 1) {
    for (const p of spots) { p.dx = -p.x * 0.05; p.dy = -p.y * 0.08; }
    for (let i = 0; i < spots.length; i += 1) {
      for (let j = i + 1; j < spots.length; j += 1) {
        const [p, q] = [spots[i], spots[j]];
        const [x, y] = [p.x - q.x, p.y - q.y];
        const push = 900 / Math.max(x * x + y * y, 1);
        p.dx += x * push; p.dy += y * push; q.dx -= x * push; q.dy -= y * push;
      }
    }
    for (const l of links) {
      const [p, q] = [at.get(l.from), at.get(l.to)];
      const [x, y] = [(q.x - p.x) * 0.12, (q.y - p.y) * 0.12];
      p.dx += x; p.dy += y; q.dx -= x; q.dy -= y;
    }
    const most = 12 * (1 - round / rounds) + 0.2;
    for (const p of spots) {
      const far = Math.hypot(p.dx, p.dy) || 1;
      p.x += (p.dx / far) * Math.min(far, most);
      p.y += (p.dy / far) * Math.min(far, most);
    }
  }
  const [left, right] = [Math.min(...spots.map((p) => p.x)), Math.max(...spots.map((p) => p.x))];
  const [top, foot] = [Math.min(...spots.map((p) => p.y)), Math.max(...spots.map((p) => p.y))];
  const scale = Math.min((WIDE - 2 * EDGE) / Math.max(right - left, 1), (HIGH - 2 * EDGE) / Math.max(foot - top, 1), 3);
  for (const p of spots) {
    p.x = WIDE / 2 + (p.x - (left + right) / 2) * scale;
    p.y = HIGH / 2 + (p.y - (top + foot) / 2) * scale;
  }
  return at;
}

function line(l, side, at) {
  const [p, q] = [at.get(l.from), at.get(l.to)];
  const far = Math.hypot(q.x - p.x, q.y - p.y) || 1;
  const [ux, uy] = [(q.x - p.x) / far, (q.y - p.y) / far];
  // Two links of one pair run beside each other, whichever way each points.
  const turn = l.from < l.to ? side : -side;
  const [ox, oy] = [-uy * turn, ux * turn];
  const point = (along, across) => `${(p.x + ox + ux * along - uy * across).toFixed(1)} ${(p.y + oy + uy * along + ux * across).toFixed(1)}`;
  const kind = KINDS[l.kind];
  const middle = far / 2;
  return svg('g', { class: `link s${kind.key}` },
    svg('path', { class: 'line', d: `M${point(0, 0)}L${point(far, 0)}` }),
    ...(BOTH.includes(l.kind) ? [] : [svg('path', { class: 'arrow', d: `M${point(middle + 6, 0)}L${point(middle - 5, 5)}L${point(middle - 5, -5)}Z` })]));
}

const key = (kind) => svg('svg', { class: `key s${kind.key}`, width: 26, height: 10, 'aria-hidden': 'true' }, svg('path', { d: 'M1 5H25' }));

function drawing({ accounts, links }, all, chosen) {
  const at = layout(accounts.map((a) => a.account.id), links);
  const beside = new Map();
  const lines = links.map((l) => {
    const pair = [Math.min(l.from, l.to), Math.max(l.from, l.to)].join();
    const nth = beside.get(pair) || 0;
    beside.set(pair, nth + 1);
    return line(l, [0, 6, -6, 12][nth], at);
  });
  const dots = accounts.map(({ account, banned }) => {
    const { x, y } = at.get(account.id);
    const name = playerName(all, account);
    const dot = svg('g', { class: `account${banned ? ' banned' : ''}${account.id === chosen ? ' chosen' : ''}`, transform: `translate(${x.toFixed(1)} ${y.toFixed(1)})` },
      svg('title', {}, banned ? `${name}, banned` : name),
      banned ? svg('rect', { x: -7, y: -7, width: 14, height: 14 }) : svg('circle', { r: 7 }),
      svg('text', { y: 21, 'text-anchor': 'middle' }, name.length > 16 ? `${name.slice(0, 15)}…` : name));
    dot.addEventListener('click', () => go(`#/players/links/${account.id}`));
    return dot;
  });
  return el('figure', { class: 'chart links' },
    el('p', { class: 'chart-read' }, Object.values(KINDS).map((kind) => el('span', { class: 'chart-value' }, key(kind), kind.title)), el('span', { class: 'chart-value' }, 'A square is a banned player. An arrow points to who was invited or given to.')),
    el('div', { class: 'plot' }, svg('svg', { viewBox: `0 0 ${WIDE} ${HIGH}`, role: 'img', 'aria-label': `A map of ${plural(accounts.length, 'player')} and ${plural(links.length, 'link')}. The table below has the same.` }, ...lines, ...dots)));
}

function draw([map, all], chosen) {
  const { accounts, links } = map;
  const by = new Map(accounts.map((a) => [a.account.id, a]));
  const who = (id) => { const one = by.get(id); return el('span', {}, playerLinkOf(all, one.account), one.banned ? [' ', tag('banned', 'bad')] : null); };
  const left = [
    map.left_out ? `${plural(map.left_out, 'linked player')} more found no room here. Open the map of one player to see theirs.` : null,
    map.crowded ? `${plural(map.crowded, 'address', 'addresses')} used by more than ${map.address_accounts_max} players ${map.crowded === 1 ? 'is' : 'are'} left out.` : null,
  ].filter(Boolean).join(' ');
  return el('div', { class: 'page' },
    notice('plain', 'This is a hint, not proof. Families share a PC and an address, and friends invite each other and give things away.'),
    links.length ? drawing(map, all, chosen) : null,
    left ? el('p', { class: 'hint' }, left) : null,
    section({ title: 'The links', text: `Shared PCs and addresses as long as they are kept, all invites, and trades of the last ${plural(map.gift_days, 'day')} in which one side gave nothing at least ${number(map.gifts_min)} times.` }, table({
      rows: links, filter: true, none: chosen ? 'Nothing links this player to another.' : 'No players are linked.', caption: 'What links which players',
      columns: [
        { title: 'Player', main: true, value: (l) => who(l.from), raw: (l) => playerName(all, by.get(l.from).account) },
        { title: 'Link', value: (l) => (BOTH.includes(l.kind) ? `both ${KINDS[l.kind].says(l)}` : KINDS[l.kind].says(l)) },
        { title: 'Other player', value: (l) => who(l.to), raw: (l) => playerName(all, by.get(l.to).account) },
      ],
      buttons: (l) => (chosen === l.to ? [] : [link(`#/players/links/${l.to}`, 'Their map')]),
    })));
}

export function linksPage({ account }) {
  const id = account ? Number(account) : null;
  return areaPage('Links', id ? 'What links this player to others, up to two steps away.' : 'What players have in common: PCs, addresses, invites and one-sided trades. All characters of a Network account count as one player.', '#/players/links',
    id ? el('p', {}, link('#/players/links', 'All players'), ' | ', link(`#/players/${id}/moderation`, 'This player')) : null,
    load(() => Promise.all([read('watch.links', id ? { account: id } : {}), people()]), (got) => draw(got, id), { lines: 8 }));
}

export const mapLink = (id) => (can('watch.links') ? link(`#/players/links/${id}`, 'Map of their links') : null);
