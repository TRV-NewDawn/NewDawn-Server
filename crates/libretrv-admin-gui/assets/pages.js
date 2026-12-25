// The account web page's rules, privacy and terms.

import { can, el, form, load, quick, read, refresh, section } from './ui.js';

const PAGE_MAX = 15000;
const PAGES = [
  ['rules', 'Rules', 'What players may and may not do.'],
  ['privacy', 'Privacy', 'What you keep about players, for how long, and how they reach you.'],
  ['terms', 'Terms', 'On what terms they play here.'],
];

function editor(texts) {
  return el('div', { class: 'described' }, PAGES.map(([page, title, about]) => {
    const text = texts[page];
    return el('details', { class: 'more' }, el('summary', {}, `${title}: ${text ? 'shown' : 'not written yet'}`),
      form({
        title: `Save ${title.toLowerCase()}`, method: 'site.page_set', submit: 'Save', fixed: { page },
        fields: [{ name: 'text', type: 'long', label: title, value: text || undefined, max: PAGE_MAX, help: `${about} "# " starts a heading, "## " a smaller one, "- " a list item, and [words](address) is a link.` }],
        done: () => `Players can read it at /${page} now.`, then: refresh,
        extra: text ? quick({ title: 'Take it away', method: 'site.page_set', fixed: { page }, confirm: { title: `Take the ${title.toLowerCase()} page away?`, text: 'Its text is deleted.', button: 'Take it away' }, done: () => 'The page is gone.', then: refresh }) : null,
      }));
  }));
}

export function sitePages() {
  return can('site.pages') && can('site.page_set') ? section({ title: 'Rules, privacy and terms', text: 'Pages of the account web page, linked at its foot and where players sign up. A page without text is not shown.' }, load(() => read('site.pages'), editor)) : null;
}

export const pagePlaces = [
  { title: 'Rules, privacy and terms', words: 'legal policy conduct gdpr text page website footer', href: '#/access', method: 'site.page_set' },
];
