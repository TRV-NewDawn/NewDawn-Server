// The day-to-day controls of the server, for its own page and the overview.
import { el, plural, refresh } from './ui.js';

export function reloaded(report) {
  const list = (title, things) => (things.length ? el('div', { class: 'described-part' }, el('h3', {}, title), el('ul', { class: 'plain-list' }, things.map((thing) => el('li', {}, thing)))) : null);
  const files = report.data_files.length;
  return el('div', { class: 'described' },
    el('p', {}, report.applied.length || files || report.build_changed ? 'The settings are read again.' : 'The settings are read again, and nothing that can change now had changed.'),
    list('In effect now', report.applied), list('Needs a restart', report.restart),
    list('Changed data files', report.data_files), list('Data files that wait for a restart', report.data_restart || []),
    report.build_changed ? el('p', {}, `The server now lets in game version ${report.build}.`) : null,
    list('Notes', report.notes),
    files && report.worlds_kept ? el('p', { class: 'hint' }, `${plural(report.worlds_kept, 'world')} that already run keep the old data until they end.`) : null);
}

// Locking and opening logins: the one that `state` leaves to do, or both without it.
export function lockSpecs(state) {
  const lock = {
    title: 'Lock logins', text: 'Only staff can come in. Players who are in stay, and it holds after a restart too.', method: 'server.lock',
    fixed: { on: true }, done: () => 'Logins are locked.', then: refresh,
  };
  const open = { title: 'Open logins', text: 'Lets everyone come in again.', method: 'server.lock', fixed: { on: false }, done: () => 'Logins are open.', then: refresh };
  return state ? [state.locked ? open : lock] : [lock, open];
}

export function reloadSpec() {
  return {
    title: 'Reload the settings', text: 'Reads trvd.yaml and the data files again, without a restart.', method: 'server.reload', submit: 'Reload',
    done: reloaded,
  };
}

const SPANS = [['0', 'At once'], ['60', 'In 1 minute'], ['300', 'In 5 minutes'], ['900', 'In 15 minutes'], ['1800', 'In 30 minutes'], ['3600', 'In 1 hour']];
const soon = (seconds) => SPANS.find(([span]) => span === String(seconds))[1].toLowerCase();

export function endingSpec(restart) {
  const verb = restart ? 'Restart' : 'Stop';
  return {
    title: `${verb} the server`, method: 'server.shutdown', submit: verb,
    text: restart ? 'Everyone leaves the game, and they can come back once it runs again.' : 'Everyone leaves the game, and nobody can play until someone starts it on the host.',
    fields: [{ name: 'seconds', type: 'select', label: 'When', options: SPANS, value: '60', help: 'Players read a countdown in chat. It takes the place of one that runs.' }],
    fixed: restart ? { restart: true } : {},
    build: ({ seconds }) => ({ seconds: Number(seconds) }),
    confirm: ({ seconds }) => ({
      title: `${verb} the server ${soon(seconds)}?`, button: verb,
      text: `${seconds ? 'Players read a countdown in chat, and all of them leave the game when it ends.' : 'All players leave the game with no warning.'} ${restart ? 'It starts again by itself where a service runs it.' : 'This page cannot start it again.'}`,
    }),
    done: (r, { seconds }) => `The server ${restart ? 'restarts' : 'stops'} ${soon(seconds)}.`, then: refresh,
  };
}
