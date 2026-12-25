// Mail to players: to one of them, or as news to all who agreed to it. Each is shown as it reads before it goes.
import { can, duration, el, facts, form, load, notice, plural, quick, read, refresh, section, table, tag, when } from './ui.js';

const TITLE_MAX = 64;
const TEXT_MAX = 5000;

// Asks for the mail, shows it, and sends it once the admin agrees; to the player `one`, or to all who agreed to news.
export function writeMail(one) {
  if (!can('mail.send')) return null;
  const preview = (r, words) => {
    const to = one ? one.name : plural(r.receivers, 'player');
    const params = one ? words : { ...words, receivers: r.receivers };
    const many = !one && r.receivers > 1;
    return el('div', { class: 'described' },
      facts([['Goes to', to], ['Subject', r.subject]]),
      el('pre', {}, r.text),
      r.receivers ? quick({
        title: `Send it to ${to}`, label: `Send it to ${to}`, method: 'mail.send', kind: 'main', fixed: params,
        confirm: { title: `Mail ${to}?`, text: many ? 'The mails go out one by one. You can stop the rest, but no mail that went out comes back.' : 'A mail that went out does not come back.', button: 'Send it', danger: false },
        done: () => (one ? `The mail to ${one.name} is on its way.` : 'The mails go out now, one by one.'), then: refresh,
      }) : notice('refused', one ? `${one.name} has no confirmed email address.` : 'Nobody agreed to news by mail.'));
  };
  return form({
    title: one ? 'Write a mail' : 'Write to all who agreed', method: 'mail.preview', submit: 'Show it first', kind: 'main', fixed: one ? { account: one.id } : {},
    fields: [
      { name: 'title', label: 'Title', max: TITLE_MAX, help: 'The server\'s name comes before it in the subject.' },
      { name: 'text', type: 'long', label: 'Text', max: TEXT_MAX, help: 'Each line is a paragraph.' },
    ],
    done: preview,
  });
}

function state(m) {
  if (m.waiting) return tag('goes out', 'wait');
  return m.stopped ? tag('stopped') : tag('done', 'in');
}

function draw({ receivers, per_day: perDay, pause_seconds: pause, mailings }) {
  const going = mailings.some((m) => m.waiting);
  return el('div', { class: 'page' },
    section({ title: 'News by mail', text: `${plural(receivers, 'player')} agreed to news on the account page and ${receivers === 1 ? 'has' : 'have'} a confirmed address. One mail goes out every ${duration(pause)}, at most ${perDay} a day.` },
      going ? notice('plain', 'A mailing goes out. Wait for it or stop it before you write another.') : writeMail(null)),
    section({ title: 'Mailings', text: 'The last 90 days.' }, table({
      rows: mailings, none: 'No news was mailed.',
      columns: [
        { title: 'Title', main: true, value: (m) => el('details', {}, el('summary', {}, m.title), el('pre', {}, m.text)), raw: (m) => m.title },
        { title: 'Started', value: (m) => when(m.at), raw: (m) => m.at },
        { title: 'By', value: (m) => m.by },
        { title: 'State', value: state },
        { title: 'Sent', value: (m) => m.sent },
        { title: 'Waiting', value: (m) => m.waiting },
        { title: 'Failed', value: (m) => m.failed },
        { title: 'Not sent', value: (m) => m.left },
      ],
      buttons: (m) => (m.waiting ? [quick({ title: 'Stop', method: 'mail.stop', fixed: { id: m.id }, confirm: { title: `Stop ${m.title}?`, text: `${plural(m.waiting, 'mail')} will not go out.`, button: 'Stop it' }, done: () => 'No more of its mails go out.', then: refresh })].filter(Boolean) : []),
    })));
}

export const mailPart = () => load(() => read('mail.mailings'), draw, { lines: 6 });
