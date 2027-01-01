// The server list: how this server is shown in every launcher.
import { can, el, form, load, notice, quick, read, refresh, section, tag, when } from './ui.js';

const REGIONS = [['africa', 'Africa'], ['asia', 'Asia'], ['europe', 'Europe'], ['middle-east', 'Middle East'], ['north-america', 'North America'], ['oceania', 'Oceania'], ['south-america', 'South America']];
const FILES = [['official', 'The official files of the version played here'], ['own', 'This server, with a warning to players']];
const TOGETHER = [['yes', 'May play at the same time'], ['no', 'Play one at a time']];

function place({ card, state, verified, trouble, at, uuid }) {
  if (!card) return notice('plain', 'Fill in the form below and save it. Your server then goes to the list by itself.');
  const now = trouble ? tag('failing', 'bad') : state === 'listed' ? tag('listed', 'in') : state === 'waiting' ? tag('waiting') : tag('not told yet');
  return el('div', { class: 'described' },
    el('p', {}, now, verified ? [' ', tag('verified', 'in')] : null, at ? [' last heard ', when(at)] : null),
    trouble ? notice('refused', trouble) : null,
    state === 'waiting' && !trouble ? el('p', {}, 'New servers are looked at before players see them.') : null,
    el('p', { class: 'hint' }, `This server's ID is ${uuid}.`));
}

function cardForm({ card, usual }) {
  return form({
    title: 'Save how it is shown', method: 'network.set', submit: 'Save',
    fields: [
      { name: 'network', label: 'Address of the list', max: 200, value: card?.network || usual || undefined, placeholder: 'https://network.example.org' },
      { name: 'description', type: 'long', label: 'Description', max: 300, optional: true, value: card?.description, help: 'One or two sentences on what your server is like.' },
      { name: 'tags', label: 'Tags', max: 120, optional: true, value: card?.tags.join(', '), help: 'Up to 5, with commas between them, such as PvE, Building, Relaxed.' },
      { name: 'region', type: 'select', label: 'Region', options: REGIONS, value: card?.region || 'europe' },
      { name: 'language', label: 'Language', max: 8, value: card?.language || 'en', help: 'Two letters, such as en or fr, or pt-PT.' },
      { name: 'room', type: 'int', label: 'Room for players (0 for no limit)', min: 0, max: 5000, value: card?.room ?? 0 },
      { name: 'files', type: 'select', label: 'Players get the game from', options: FILES, value: card?.files || 'own' },
      { name: 'characters', type: 'int', label: 'Characters for one Network account', min: 1, max: 50, value: card?.characters ?? 6, help: 'Counts with Network accounts on. Who has more already keeps them.' },
      { name: 'together', type: 'select', label: 'Characters of one Network account', options: TOGETHER, value: card?.together === false ? 'no' : 'yes' },
    ],
    build: ({ tags, description, together, ...rest }) => {
      const list = (tags || '').split(',').map((one) => one.trim()).filter(Boolean);
      if (list.length > 5) throw new Error('At most 5 tags.');
      return { ...rest, description: description || '', tags: list, together: together === 'yes' };
    },
    done: (now) => (now.trouble ? `Saved, but the list did not take it: ${now.trouble}` : 'Saved. The list knows it now.'), then: refresh,
  });
}

function colours({ launcher_colours: now }) {
  return el('div', { class: 'described' },
    form({
      title: 'Save the colours', method: 'site.launcher_colours', submit: 'Save',
      fields: [
        { name: 'accent', label: 'Play button', max: 7, value: now?.[0], placeholder: '#ffc526' },
        { name: 'main', label: 'Window', max: 7, value: now?.[1], placeholder: '#4a1fa3', help: 'The launcher keeps words readable on any colour.' },
      ],
      done: () => 'Launchers take them from their next look at the server.', then: refresh,
      extra: now ? quick({ title: 'Take them away', method: 'site.launcher_colours', fixed: {}, done: () => 'Launchers show their own colours again.', then: refresh }) : null,
    }));
}

export function launcherColours() {
  return can('site.launcher_colours') && can('server.state') ? section({ title: 'Launcher colours', text: 'The launcher takes these while a player has your server selected.' }, load(() => read('server.state'), colours)) : null;
}

export function networkPart() {
  return load(() => read('network.show'), (now) => el('div', { class: 'page' },
    section({ title: 'Now' }, place(now)),
    can('network.set') ? section({ title: 'How it is shown', text: 'The name comes from trvd.yaml. Put logo.png and banner.png in the folder network beside the secrets for pictures.' }, cardForm(now)) : null), { lines: 8 });
}
