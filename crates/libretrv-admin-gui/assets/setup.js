// The setup of sign-up on the account web page: a window with the mail server, its test, the human
// check and the switch itself. What each step saves stays, so it can be closed and gone on with.
import { el, facts, form, icon, notice, read, refresh, toast } from './ui.js';

const SECURITY = [
  ['starttls', 'STARTTLS, the usual'],
  ['tls', 'TLS from the start'],
  ['none', 'Not encrypted'],
];
const TEXT_MAX = 254;
const KEY_MAX = 128;

const STEPS = [
  { title: 'Mail server', done: ({ setup }) => !!setup.mail, draw: mailServer },
  { title: 'Test mail', done: ({ setup }) => setup.mail_proven, draw: testMail },
  { title: 'Human check', done: ({ setup }) => !!setup.captcha, draw: humanCheck },
  { title: 'Sign-ups', done: (status) => status.signup === 'open', draw: turnOn },
];

const reached = ({ setup }) => (!setup.mail ? 0 : !setup.mail_proven ? 1 : 3);
const firstOpen = (status) => (reached(status) < 3 ? reached(status) : status.setup.captcha || status.signup === 'open' ? 3 : 2);

export const ready = ({ setup }) => setup.mail_proven;

// Opens the window. `approval`: the choice made on the page, for the last step.
export async function openSetup(approval) {
  const dialog = document.getElementById('setup');
  let status = await read('auth.status').catch((error) => { toast(error.message, 'refused'); return null; });
  if (!status) return;
  const show = (at, now = status) => {
    status = now;
    const step = STEPS[at];
    const turn = { status, approval, show, next: (then) => show(at + 1, then), close: () => dialog.close() };
    dialog.replaceChildren(
      el('header', {}, el('h2', { id: 'setup-title' }, 'Sign-up on the web page'),
        el('button', { type: 'button', class: 'bare', 'aria-label': 'Close', onclick: () => dialog.close() }, icon('close'))),
      el('ol', { class: 'steps' }, STEPS.map(({ title, done }, i) => el('li', { class: done(status) ? 'done' : undefined },
        el('button', { type: 'button', 'aria-current': i === at ? 'step' : undefined, disabled: i > reached(status), onclick: () => show(i) },
          el('span', { class: 'lamp', 'aria-hidden': 'true' }), title, done(status) ? el('span', { class: 'unseen' }, ', done') : null)))),
      el('div', { class: 'step' }, step.draw(turn)));
    dialog.scrollTop = 0;
    (dialog.querySelector('.step input:not([type="checkbox"])') || dialog.querySelector('[aria-current="step"]')).focus();
  };
  dialog.addEventListener('close', () => { dialog.replaceChildren(); refresh(); }, { once: true });
  dialog.showModal();
  show(firstOpen(status));
}

function mailServer({ status, next }) {
  const kept = status.setup.mail;
  return [
    el('p', {}, 'Each new player gets a code by mail, to prove that the address is theirs. This server sends it.'),
    kept && status.signup === 'open' ? notice('plain', 'Sign-ups are open. When you change the mail server, nobody new can join until its test is done.') : null,
    form({
      title: 'Save and go on', method: 'mail.set',
      fields: [
        { name: 'host', label: 'Mail server', value: kept?.host, placeholder: 'mail.example.org', max: TEXT_MAX },
        { name: 'port', type: 'int', label: 'Port', value: kept?.port, min: 1, max: 65535, optional: true, help: 'Empty for the usual one.' },
        { name: 'security', type: 'select', label: 'Connection', options: SECURITY, value: kept?.security || 'starttls' },
        { name: 'from', type: 'email', label: 'The mail comes from', value: kept?.from, placeholder: 'no-reply@example.org', max: TEXT_MAX },
        { name: 'username', label: 'User name', value: kept?.username, optional: true, max: TEXT_MAX },
        { name: 'password', type: 'password', label: 'Password', optional: true, help: kept?.password ? 'One is set. Empty keeps it.' : 'It is kept on the server and never shown again.' },
      ],
      done: () => 'Saved.', then: next,
    }),
  ];
}

function testMail({ status, show, next }) {
  const { mail, mail_proven: proven, testing } = status.setup;
  const send = (title) => form({
    title, method: 'mail.test',
    fields: [{ name: 'to', type: 'email', label: 'Your own address', value: testing || undefined, max: TEXT_MAX }],
    done: () => 'Sent.', then: (now) => show(1, now),
  });
  if (proven && !testing) {
    return [
      notice('done', `${mail.host} works: a code sent through it came back.`),
      el('div', { class: 'form-end' }, el('button', { type: 'button', class: 'main', onclick: () => next() }, 'Go on')),
      el('details', { class: 'more' }, el('summary', {}, 'Test it again'), send('Send a code')),
    ];
  }
  if (!testing) return [el('p', {}, `Send a code through ${mail.host} to an address that you can read, then type it here.`), send('Send a code')];
  return [
    el('p', {}, `A code went to ${testing}. It works for 15 minutes.`),
    form({
      title: 'Check the code', method: 'mail.confirm',
      fields: [{ name: 'code', type: 'digits', label: 'Code in the mail', max: 12 }],
      done: () => 'It works.', then: next,
    }),
    el('details', { class: 'more' }, el('summary', {}, 'Nothing came'),
      el('p', {}, 'Look in the spam folder first. If it is not there either, check the mail server\'s settings or send another code.'), send('Send another code')),
  ];
}

function humanCheck({ status, show, next }) {
  const { captcha, host } = status.setup;
  return [
    el('p', {}, 'Cloudflare Turnstile checks that a person fills in the sign-up form, not a program. Make a widget in Cloudflare\'s dashboard',
      host ? [' with the hostname ', el('strong', {}, host)] : null, ' and paste its two keys here.'),
    form({
      title: 'Save and go on', method: 'captcha.set',
      fields: [
        { name: 'site_key', label: 'Site key', value: captcha || undefined, max: KEY_MAX },
        { name: 'secret', type: 'password', label: 'Secret key', optional: !!captcha, help: captcha ? 'One is set. Empty keeps it.' : 'It is kept on the server and never shown again.' },
      ],
      done: () => 'Saved.', then: next,
      extra: captcha ? null : el('button', { type: 'button', class: 'quiet', onclick: () => next() }, 'Go on without it'),
    }),
    captcha ? form({ title: 'Take the check away', method: 'captcha.set', submit: 'Take the check away', kind: 'quiet', done: () => 'Gone.', then: (now) => show(2, now) }) : null,
  ];
}

function turnOn({ status, approval, close }) {
  const { mail, captcha } = status.setup;
  const open = status.signup === 'open';
  const summary = facts([
    ['Codes are sent by', mail.host],
    ['From', mail.from],
    ['Human check', captcha ? 'on' : 'off'],
  ]);
  if (open) {
    return [
      notice('done', 'Anyone can sign up on the account web page now.'), summary,
      el('div', { class: 'form-end' }, el('button', { type: 'button', class: 'main', onclick: close }, 'Close')),
    ];
  }
  return [
    el('p', {}, 'Everything is ready. Anyone who finds the account web page can then make an account with their email address, and the game\'s login window signs up nobody new.'), summary,
    captcha ? null : notice('plain', 'Without the human check, a program can ask for many codes. The server still limits how many it sends.'),
    form({
      title: 'Let anyone sign up', method: 'auth.signup', fixed: { mode: 'open', web: true },
      fields: [{ name: 'approval', type: 'bool', label: 'Let each new player in myself', help: 'They wait on the Access page until you let them in.', value: approval ?? status.approval }],
      build: (values) => (values.approval === status.approval ? {} : values),
      done: () => 'Anyone can sign up now.', then: () => { close(); toast('Anyone can sign up now.'); },
    }),
  ];
}
