// Webhooks: which other programs are told what happens, and how each does.
import { can, el, empty, form, link, load, notice, quick, read, refresh, secret, section, table, tag, when, words } from './ui.js';

const FORMATS = [['discord', 'A message for Discord'], ['json', 'JSON for a program']];

const shown = ({ secret: made }) => el('div', { class: 'described' }, el('p', {}, 'Its secret, with which the other program checks that a message is from this server. Discord needs none.'), secret(made));

function hookForm(kinds, hook, then) {
  return form({
    title: hook ? `Change ${hook.name}` : 'Add a webhook', method: 'webhook.save', submit: hook ? 'Save it' : 'Add it', fixed: hook ? { id: hook.id } : {},
    fields: [
      { name: 'name', label: 'Name', max: 64, value: hook?.name },
      { name: 'url', label: 'Address', max: 500, optional: !!hook, placeholder: hook ? `The one it has, at ${hook.host}` : 'hooks.example.org/abc, with https in front', help: 'It is kept like a password and not shown again.' },
      { name: 'format', type: 'select', label: 'What it gets', options: FORMATS, value: hook?.format || 'discord' },
      ...kinds.map((kind) => ({ name: `tell_${kind}`, type: 'bool', label: words(kind), optional: true, value: !!hook?.kinds.includes(kind) })),
    ],
    build: ({ name, url, format, ...ticked }) => {
      const picked = kinds.filter((kind) => ticked[`tell_${kind}`]);
      if (!picked.length) throw new Error('Tick at least one thing to tell.');
      return { name, format, kinds: picked, ...(url ? { url } : {}) };
    },
    done: hook ? () => 'Saved.' : shown, then,
  });
}

const state = (h) => {
  if (!h.on) return el('span', {}, tag('off'), h.why ? ` ${h.why}` : null);
  return h.why ? el('span', {}, tag('failing', 'bad'), ` ${h.why}`, h.next ? [', next try ', when(h.next)] : null) : tag('on', 'in');
};

function hooksTable(hooks) {
  return table({
    rows: hooks, none: 'Nobody is told yet.',
    columns: [
      { title: 'Name', main: true, value: (h) => h.name },
      { title: 'Where', value: (h) => h.host },
      { title: 'Is told', value: (h) => h.kinds.map(words).join(', ') },
      { title: 'State', value: state },
      { title: 'Last told', value: (h) => (h.sent ? when(h.sent) : 'never'), raw: (h) => h.sent || '' },
    ],
    buttons: (h) => (can('webhook.save') ? [
      link(`#/server/webhooks/${h.id}`, 'Change'),
      quick({ title: 'Test', method: 'webhook.test', fixed: { id: h.id }, done: (t) => (t.ok ? `${h.name} took the test.` : `${h.name} did not take the test: ${t.why}.`) }),
      quick({ title: h.on ? 'Turn off' : 'Turn on', method: 'webhook.switch', fixed: { id: h.id, on: !h.on }, done: () => (h.on ? `${h.name} is off.` : `${h.name} is told from now on.`), then: refresh }),
      quick({ title: 'Delete', method: 'webhook.delete', kind: 'bare', fixed: { id: h.id }, confirm: { title: `Delete ${h.name}?`, text: 'It is told nothing more.', button: 'Delete it' }, done: () => `${h.name} is deleted.`, then: refresh }),
    ] : []),
  });
}

function change(got, id) {
  const hook = got.webhooks.find((one) => one.id === Number(id));
  const back = link('#/server/webhooks', 'All webhooks');
  if (!hook) return empty('This webhook is not there any more.', back);
  if (!can('webhook.save')) return notice('refused', 'Your role cannot change it.');
  return el('div', { class: 'page' },
    section({ title: `Change ${hook.name}` }, hookForm(got.kinds, hook), back),
    section({ title: 'Its secret' }, form({
      title: 'New secret', text: 'The one it has stops at once.', method: 'webhook.secret', fixed: { id: hook.id }, submit: 'Make a new secret',
      confirm: { title: `Make a new secret for ${hook.name}?`, text: 'Messages are signed with the new one from then on.', button: 'Make a new secret' },
      done: shown,
    })));
}

export function webhooksPart(id) {
  if (id) return load(() => read('webhook.list'), (got) => change(got, id), { lines: 8 });
  const list = el('div');
  const again = () => list.replaceChildren(load(() => read('webhook.list'), (got) => hooksTable(got.webhooks)));
  again();
  return el('div', { class: 'page' },
    section({ title: 'Who is told' }, list),
    can('webhook.save') ? section({ title: 'Tell another program', text: 'Players who keep their profile or places to themselves are left out of rare drops and contests.' }, load(() => read('webhook.list'), (got) => hookForm(got.kinds, null, again))) : null);
}
