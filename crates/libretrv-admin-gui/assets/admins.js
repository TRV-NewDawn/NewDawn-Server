// Who may use this page in their own name, and what each may do.
import {
  actions, can, el, load, me, notice, quick, read, refresh, section, table, when,
} from './ui.js';

const LOGIN_MAX = 64;
const NAME_MAX = 40;

const ROLES = [
  ['owner', 'Owner', 'Everything, and the only one who manages the admins.'],
  ['admin', 'Admin', 'Everything but managing the admins.'],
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

export function adminsPart() {
  return [
    me ? null : unnamed(),
    section({}, load(() => read('admins.list'), (report) => [list(report), changes(report)], { lines: 4 })),
  ];
}
