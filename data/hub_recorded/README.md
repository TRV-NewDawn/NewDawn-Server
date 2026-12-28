# The official hub's data

What the official hub of build 103-481 sent on 2026-12-28, for the hub trvd builds itself. It names
no player. Every item, currency and store product of the stores is in the install of 103-475.

- `scheduled_events.body`, `titles.body`, `item_limits.body`: the bodies of the services' components
  0x2FA, 0x80C and 0x3C2, which `data/hub.yaml` names.
- `stores.pack`: the merchants. Each is a u16 length, its prefab, a u32 length and the body of its
  component 0x218, little endian, in order of prefab. `data/merchants.yaml` says which of them sell.
