# Webhooks

With the feature `webhooks` on, trvd tells other programs what happens on the server. An admin adds an https address on
the admin page under Apps and webhooks, or with `trvctl webhook add`, which reads the address from its input, and picks the
kinds of events. There are at most 10. The kinds are those of the app feed ([API](api.md)): `rare_drop`, `contest_won`,
`server_up` and `server_down` are public; the others name players and their bans, reports or sign-ins, so send those only to
a place that staff alone read.

A player who keeps their profile or their places to themselves is left out of the public kinds.

## What is sent

A `POST` with a JSON body. In the format `json`:

```json
{
  "type": "rare_drop",
  "timestamp": "2027-01-15T18:00:00Z",
  "server": "My server",
  "data": {
    "id": 1234,
    "player": { "id": 7, "name": "Rick" },
    "details": { "item": "item/example", "item_name": "Example", "source": "boss" }
  }
}
```

`player` is null for what is about no player. The format `discord` sends one sentence that a Discord channel's webhook
takes, and which mentions nobody.

## Checking that it is from the server

The messages are signed as [Standard Webhooks](https://www.standardwebhooks.com) describes. Each has three headers:

- `webhook-id`: the same each time the same event is sent. A message can come twice, so leave out an id you had before.
- `webhook-timestamp`: when it was sent, in Unix seconds. Refuse one that is more than five minutes off.
- `webhook-signature`: `v1,` and the base64 of the HMAC-SHA256 of `id.timestamp.body`.

The key is the secret without `whsec_`, decoded from base64. The secret is shown once; `webhook.secret` makes another, and
the one before stops at once.

```python
import base64, hashlib, hmac

def is_genuine(secret, headers, body: bytes):
    key = base64.b64decode(secret.removeprefix("whsec_"))
    signed = f"{headers['webhook-id']}.{headers['webhook-timestamp']}.".encode() + body
    own = "v1," + base64.b64encode(hmac.new(key, signed, hashlib.sha256).digest()).decode()
    return hmac.compare_digest(own, headers["webhook-signature"])
```

## When it fails

Any answer from 200 to 299 within 10 seconds is a success. After another one trvd waits 30 seconds, then 2, 10 and 30
minutes, 1 hour, and then 3 hours each time, or longer when `Retry-After` asks for it (6 hours at most). The events wait
too, and those older than a day are left out. An address that fails for a day is switched off, and one that answers 410 at
once; the admin page and the audit log say so. Switched on again, it is told of what happens from then on.

`server_down` is sent while trvd stops, for at most 3 seconds, and else after the next start. After a crash there is none;
`server_up` then says `"after_crash": true`.

## What is refused

Only https with a valid certificate and a host name. The name is looked up for each connection, and when any of its addresses
is private, loopback, link-local or otherwise not of the internet at large, nothing is sent. Redirects are not followed, and
a proxy from the environment is not used.
