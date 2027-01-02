// Who may use this page in their own name, and what each may do.
import {
  actions, can, el, empty, facts, load, me, notice, people, playerLink, quick, read, refresh, section, table, when, words, worlds,
} from './ui.js';

const LOGIN_MAX = 64;
const NAME_MAX = 40;

const ROLES = [
  ['owner', 'Owner', 'Everything, and the only one who manages the admins and downloads backups.'],
  ['admin', 'Admin', 'Everything but managing the admins and downloading backups.'],
  ['moderator', 'Moderator', 'Bans, mutes, kicks, reports and notes.'],
  ['event_host', 'Event host', 'Challenges, PvP matches, creatures, moving players and talking to everyone.'],
  ['read_only', 'Read only', 'Looks at players, worlds and the server, without anyone\'s mail or internet address, and changes nothing.'],
];
export const roleName = (role) => ROLES.find(([key]) => key === role)[1];

const unnamed = () => notice('plain', el('p', {}, 'This page is not told who uses it, so everyone who opens it can do everything. The names and roles below count once it is started with the address of its sign-in proxy.'));

function list({ admins }) {
  return table({
    rows: admins, none: 'Nobody is on the list yet. The first one has to be an owner.',
    columns: [
      { title: 'Name', main: true, value: (a) => (me && me.id === a.id ? `${a.name} (you)` : a.name) },
      { title: 'Signs in as', value: (a) => a.login },
      { title: 'Role', value: (a) => roleName(a.role) },
      { title: 'Added', value: (a) => when(a.added_at) },
    ],
    buttons: can('admins.remove') ? (a) => quick({
      title: `Remove ${a.name}`, label: 'Remove', method: 'admins.remove', fixed: { id: a.id },
      confirm: { text: 'They cannot use this page any more. What they did keeps their name in the audit log.', button: 'Remove' },
      done: () => `${a.name} is no admin any more.`, then: refresh,
    }) : null,
  });
}

function changes({ admins }) {
  const pick = { name: 'id', label: 'Who', type: 'select', options: admins.map((a) => [String(a.id), `${a.name}, ${roleName(a.role).toLowerCase()}`]) };
  return actions(
    {
      title: 'Add an admin', text: 'Lets someone use this page in their own name.', method: 'admins.add', submit: 'Add',
      fields: [
        { name: 'login', label: 'Signs in as', max: LOGIN_MAX, help: 'The name they sign in to this page with, before it opens.' },
        { name: 'name', label: 'Name', max: NAME_MAX, help: 'The audit log shows it.' },
        { name: 'role', label: 'Role', type: 'choice', options: ROLES, value: admins.length ? undefined : 'owner' },
      ],
      done: (a) => `${a.name} is an admin now.`, then: refresh,
    },
    admins.length ? {
      title: 'Change an admin', text: 'Gives them another name or another role, from their next click on.', method: 'admins.set', submit: 'Change',
      fields: [pick, { name: 'name', label: 'New name', max: NAME_MAX, optional: true }, { name: 'role', label: 'New role', type: 'choice', options: ROLES, optional: true }],
      build: ({ id, name, role }) => {
        if (!name && !role) throw new Error('Type a name or choose a role.');
        return { id: Number(id), ...(name ? { name } : {}), ...(role ? { role } : {}) };
      },
      done: (a) => `${a.name}: ${roleName(a.role).toLowerCase()}.`, then: refresh,
    } : null);
}

// ----- a second admin ----------------------------------------------------------------------

// What waits, as a person says it.
const ASKS = {
  'account.delete': 'Delete the account of @', 'account.reset_profile': 'Reset the profile of @', 'account.restore': 'Restore a copy of the profile of @',
  'world.reset': 'Discard the block edits of @', 'world.regen': 'Make the ground of @ anew', 'club.purge': 'Purge a club for good', 'club.import': 'Replace the world of a club',
  'boards.clear': 'Clear a leaderboard', 'claims.grant_all': 'Send everyone a gift', 'goals.save': 'Set a community goal with a gift', 'account.reclaim_names': 'Free the unused names',
};

function asked({ method, params }, all, rooms) {
  const known = all.find((p) => p.id === params.account);
  const room = rooms.find((w) => w.id === params.world);
  const what = 'account' in params ? playerLink(known || params.account) : 'world' in params ? (room ? room.name : `world ${params.world}`) : null;
  const [before, after] = (ASKS[method] || words(method)).split('@');
  return el('span', {}, el('strong', {}, before, what, after));
}

// The rest of what would run, so that the second admin sees all they agree to.
function rest({ params }) {
  const plain = Object.entries(params).filter(([key]) => !['account', 'world', 'confirm'].includes(key));
  return plain.length ? facts(plain.map(([key, value]) => [words(key), typeof value === 'object' ? JSON.stringify(value) : String(value)])) : null;
}

function waitingList([rows, all, rooms]) {
  if (!rows.length) return empty('Nothing waits for a second admin.');
  return el('ul', { class: 'rows' }, rows.map((one) => {
    const mine = me && me.id === one.asked_by;
    const settle = (title, label, method, done) => quick({ title, label, method, fixed: { id: one.id }, kind: method === 'approvals.agree' ? 'danger' : 'quiet', done, then: refresh,
      confirm: method === 'approvals.agree' ? { title: 'Agree to this?', text: `It runs at once. ${one.asked_name} asked for it.`, button: 'Agree' } : () => null });
    return el('li', {}, el('div', {}, asked(one, all, rooms), rest(one), el('p', { class: 'hint' }, `${mine ? 'You' : one.asked_name} asked `, when(one.asked_at), ', lapses ', when(one.ends_at), '.')),
      el('div', { class: 'part-actions' }, me && !mine ? settle('Agree', 'Agree', 'approvals.agree', () => 'Agreed, and done.') : null,
        settle(mine ? 'Take it back' : 'Refuse', mine ? 'Take it back' : 'Refuse', 'approvals.refuse', () => 'Called off.')));
  }));
}

function secondSwitch({ admins, second }) {
  const able = admins.filter((a) => ['owner', 'admin'].includes(a.role)).length;
  const what = 'Deleting or resetting an account, putting back an old copy of one, resetting a world, purging a club, clearing a leaderboard, freeing names and gifts to everyone wait until another owner or admin agrees.';
  return [
    el('p', { class: 'part-text' }, what, ` ${second ? 'This is on.' : 'This is off.'}`),
    second && !me ? notice('refused', 'It has no effect here: this page is not told who uses it, so nobody can be asked to agree.') : null,
    !can('admins.second') ? null : second ? quick({ title: 'Turn it off', method: 'admins.second', fixed: { on: false }, confirm: { text: 'One admin alone can do all of it again.', button: 'Turn it off' }, done: () => 'One admin is enough again.', then: refresh })
      : able < 2 ? el('p', { class: 'hint' }, 'It takes two owners or admins to turn this on.')
        : quick({ title: 'Turn it on', method: 'admins.second', fixed: { on: true }, done: () => 'A second admin has to agree from now on.', then: refresh }),
  ];
}

export function adminsPart() {
  let held = null;
  const report = () => { held = held || read('admins.list'); return held; };
  return [
    me ? null : unnamed(),
    section({ id: 'waiting', title: 'Waiting for a second admin' }, load(() => Promise.all([read('approvals.list'), people(), can('world.list') ? worlds() : []]), waitingList)),
    section({ title: 'Who' }, load(report, list, { lines: 4 })),
    can('admins.add') ? section({ title: 'Add or change' }, load(report, changes)) : null,
    section({ title: 'Ask a second admin' }, load(report, secondSwitch)),
  ];
}
