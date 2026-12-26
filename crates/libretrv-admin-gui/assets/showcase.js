// The build showcase: its rounds, and the builds that players sent into one.
import { action, actions, can, el, empty, form, link, load, number, playerLink, plural, quick, read, refresh, section, table, tag, when } from './ui.js';

const STATES = { waiting: ['to look at', 'wait'], shown: ['shown', 'in'], refused: ['not shown', 'quiet'] };
const WHAT = (build) => (build.club ? `Club world of ${build.club}` : `Cornerstone ${build.cornerstone}`);

function picture(build) {
  return load(() => read('showcase.picture', { id: build.id }), ({ png }) => el('img', {
    class: 'build', src: `data:image/png;base64,${png}`, alt: `${build.title}, seen from above one corner`,
  }), { lines: 4 });
}

function refuse(build, open) {
  return action({
    title: build.state === 'shown' ? 'Take it away' : 'Refuse it', method: 'showcase.decide', fixed: { id: build.id, show: false }, submit: 'Do not show it', danger: false, open,
    text: build.state === 'shown' ? 'Nobody sees it any more.' : 'Nobody else gets to see it.',
    fields: [{ name: 'reason', label: 'Why', max: 200, help: 'The player reads it on the website.' }],
    done: () => `${build.title} is not shown.`, then: refresh,
  });
}

const show = (build, closed) => (closed || build.state === 'shown' ? null : quick({
  title: 'Show it to everyone', method: 'showcase.decide', kind: 'main', fixed: { id: build.id, show: true }, done: () => `${build.title} is shown.`, then: refresh,
}));

function waiting(build, closed) {
  return el('details', { class: 'action', 'data-key': `build-${build.id}` },
    el('summary', {}, el('span', { class: 'action-title' }, build.title), el('span', { class: 'action-text' }, `${WHAT(build)}, by ${build.name}`)),
    el('div', { class: 'part' }, picture(build),
      build.text ? el('blockquote', { class: 'written' }, build.text) : null,
      el('p', {}, 'Sent by ', playerLink({ id: build.account, label: build.name }), ' ', when(build.sent), '.'),
      show(build, closed), refuse(build)));
}

function builds(list, round) {
  const done = list.filter((build) => build.state !== 'waiting');
  const wait = list.filter((build) => build.state === 'waiting');
  return el('div', { class: 'page' },
    section({ title: 'To look at', text: wait.length ? '' : 'No build waits.' }, wait.length ? actions(...wait.map((build) => waiting(build, round.closed))) : null),
    section({ title: `Builds of ${round.title}` }, table({
      rows: done, none: 'No build is decided yet.', more: 30, filter: true, open: (b) => `#/worlds/showcase/${round.id}/${b.id}`,
      columns: [
        { title: 'Build', main: true, value: (b) => b.title },
        { title: 'What', value: WHAT },
        { title: 'Player', value: (b) => playerLink({ id: b.account, label: b.name }), raw: (b) => b.name },
        { title: 'State', value: (b) => tag(...STATES[b.state]), raw: (b) => b.state },
        { title: 'Why', value: (b) => b.reason || '' },
        { title: 'Votes', end: true, value: (b) => number(b.votes), raw: (b) => b.votes },
        { title: 'Place', end: true, value: (b) => (b.place ? number(b.place) : ''), raw: (b) => b.place || 1e9 },
      ],
    })));
}

function rounds(list) {
  const open = list.find((round) => !round.closed);
  const set = open ? null : form({
    title: 'Open a round', method: 'showcase.open', submit: 'Open it',
    fields: [
      { name: 'title', label: 'Name', max: 60, help: 'Everyone sees it on the website.' },
      { name: 'winners', type: 'int', label: 'Places', min: 1, max: 10, value: 3 },
      { name: 'minutes', type: 'int', label: 'Minutes an account must have played to vote', min: 0, max: 60000, value: 300 },
    ],
    done: () => 'The round is open.', then: refresh,
  });
  return section({ title: 'Rounds' },
    table({
      rows: list, none: 'There was no round yet.', more: 10, open: (r) => `#/worlds/showcase/${r.id}`,
      columns: [
        { title: 'Round', main: true, value: (r) => r.title },
        { title: 'State', value: (r) => (r.closed ? el('span', {}, 'closed ', when(r.closed)) : tag('open', 'in')), raw: (r) => r.closed || '' },
        { title: 'Opened', value: (r) => when(r.opened), raw: (r) => r.opened },
        { title: 'To look at', end: true, value: (r) => number(r.waiting), raw: (r) => r.waiting },
        { title: 'Shown', end: true, value: (r) => number(r.shown), raw: (r) => r.shown },
        { title: 'Votes', end: true, value: (r) => number(r.votes), raw: (r) => r.votes },
        { title: 'Voters have played', value: (r) => plural(r.minutes, 'minute'), raw: (r) => r.minutes },
      ],
      buttons: (r) => (r.closed ? [] : [quick({
        title: 'Close', method: 'showcase.close', kind: 'bare', fixed: { id: r.id },
        confirm: { title: `Close ${r.title}?`, text: `The ${plural(r.winners, 'build')} with the most votes get a place and go to the front page. It cannot be opened again.`, button: 'Close it' },
        done: () => `${r.title} is closed.`, then: refresh,
      })].filter(Boolean)),
    }),
    set ? el('div', { class: 'part' }, el('h3', {}, 'Open a round'), set) : null);
}

function one(build, round) {
  return section({ title: build.title, text: `${WHAT(build)}, by ${build.name}` }, picture(build),
    build.text ? el('blockquote', { class: 'written' }, build.text) : null,
    build.reason ? el('p', {}, `Not shown: ${build.reason}`) : null,
    show(build, round.closed), build.state === 'refused' ? null : refuse(build, true),
    link(`#/worlds/showcase/${round.id}`, 'All builds of the round'));
}

function draw(got, id) {
  const round = got.rounds.find((r) => r.id === got.round);
  if (id) {
    const build = got.builds.find((b) => b.id === Number(id));
    return build ? one(build, round) : empty('This build is not there any more.', link('#/worlds/showcase', 'The showcase'));
  }
  return el('div', { class: 'page' }, rounds(got.rounds), round ? builds(got.builds, round) : null);
}

export function showcasePart({ round, build }) {
  return load(() => read('showcase.list', round ? { round: Number(round) } : {}), (got) => draw(got, build), { lines: 6 });
}
