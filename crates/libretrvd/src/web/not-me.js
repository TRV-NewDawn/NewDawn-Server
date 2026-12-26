// Takes the key out of the address of a mailed link, where no server log sees it. Unlike reset.js it sends nothing:
// the button does, so that a mail scanner that opens the link signs nobody out.
'use strict';

function take() {
  const key = location.hash.slice(1);
  if (!key) return;
  history.replaceState(null, '', location.pathname);
  document.getElementById('disown-token').value = key;
}

addEventListener('hashchange', take);
take();
