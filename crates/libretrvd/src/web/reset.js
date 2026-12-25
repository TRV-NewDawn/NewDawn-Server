// Takes the key out of the address of a mailed link, where no server log sees it, and goes on with it.
'use strict';

function go() {
  const key = location.hash.slice(1);
  if (!key) return;
  history.replaceState(null, '', location.pathname);
  const input = document.getElementById('link-token');
  input.value = key;
  input.form.requestSubmit();
}

addEventListener('hashchange', go);
go();
