// Asks the browser for a passkey, or to make one, and posts what it answers.
'use strict';

const form = document.getElementById('passkey');
const line = document.getElementById('passkey-line');
const button = form.querySelector('button');

const read = (text) => Uint8Array.from(atob(text.replaceAll('-', '+').replaceAll('_', '/')), (c) => c.charCodeAt(0));
const write = (bytes) => btoa(String.fromCharCode(...new Uint8Array(bytes))).replaceAll('+', '-').replaceAll('/', '_').replaceAll('=', '');

const say = (text) => {
  line.textContent = text;
  line.hidden = !text;
};

async function ask() {
  const asked = JSON.parse(form.dataset.ask);
  asked.challenge = read(asked.challenge);
  if (form.dataset.how === 'create') {
    asked.user.id = read(asked.user.id);
    for (const known of asked.excludeCredentials ?? []) known.id = read(known.id);
    const made = await navigator.credentials.create({ publicKey: asked });
    return {
      id: made.id, rawId: write(made.rawId), type: made.type,
      response: { attestationObject: write(made.response.attestationObject), clientDataJSON: write(made.response.clientDataJSON) },
    };
  }
  const got = await navigator.credentials.get({ publicKey: asked });
  const { authenticatorData, clientDataJSON, signature, userHandle } = got.response;
  return {
    id: got.id, rawId: write(got.rawId), type: got.type,
    response: {
      authenticatorData: write(authenticatorData), clientDataJSON: write(clientDataJSON), signature: write(signature),
      userHandle: userHandle && write(userHandle),
    },
  };
}

form.addEventListener('submit', async (event) => {
  event.preventDefault();
  if (button.disabled) return;
  button.disabled = true;
  say('');
  try {
    form.elements.answer.value = JSON.stringify(await ask());
    form.submit();
  } catch (error) {
    button.disabled = false;
    say(error.name === 'InvalidStateError' ? 'This device has a passkey for your account already.' : 'Your browser gave no passkey. You can try again.');
  }
});

if (!window.PublicKeyCredential) {
  button.disabled = true;
  say('This browser has no passkeys. Use your password.');
}
