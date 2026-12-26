# Features

What trvd does beside the game is made of features that an admin switches one by one while it runs. All are off until
`features` in `trvd.yaml` or a switch says otherwise.

```sh
trvctl feature list
trvctl feature on themes bug_reports
trvctl feature off themes
```

The admin page has the same under Server > Features. A switch is kept over `trvd.yaml` and survives a restart.

A feature may need something else: a mail server that is set up and tested, the HTTP API, or another feature. It is refused
while that is missing. When something it needs goes away later, it stays switched on and waits. What a feature kept is not
deleted while it is off.

## Adding one

1. Add a line to the list in `crates/libretrv-admin/src/feature.rs`: its name, title, one sentence, and what it needs.
2. Ask `shared.feature_on(Feature::X)` at each way in: its routes, links, fields of `launcher.json`, mails and jobs. While it
   is off a route answers 404, and no link or field of it shows.
3. Test that the rest works with it off.

A new page or mail has its words in `crates/libretrvd/src/texts`, one file per language with the same keys, and none in the
code: `t!("section.key", name = value)` gives one with its values escaped. [languages.md](languages.md) says more.
