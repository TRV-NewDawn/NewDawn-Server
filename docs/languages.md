# Languages

With the feature `languages` on, the website and the mails come in the reader's language: English, German, Spanish, French,
Portuguese of Portugal, Russian, Thai, Simplified Chinese, Japanese or Korean. With it off everything is English.

A page is in the language that the visitor picked at its foot, else the signed-in player's, else the one that the browser asks
for, else `site.language`. The pick is kept in a cookie that holds nothing but the language, and on the account when the
player is signed in. Mails to a player come in the account's language; a mail before there is an account comes in the page's.

```yaml
site:
  # The ones to offer; all when this is left out.
  languages: [en, de, pt-PT]
  # The one for a visitor whose browser asks for none of them.
  language: en
```

Not translated: the admin panel, `trvctl`, logs, the HTTP API and the technical parts of its page, what admins write, and the
names from the game's files.

## The files

Each language has one file in `crates/libretrvd/src/texts`, built into trvd. English is `en.txt`, and the others have the same
sections and keys:

```
[signin]
new_here = New here?
```

- `{name}` is a place for a value. A translation has the same places, in any order.
- `<strong>`, `<code>` and links are HTML, and a translation has the same ones. Quotation marks are the language's own, never
  `"`, as a text may stand inside an attribute.
- `|` parts the forms of a number: `{count} day|{count} days`. Russian has three (1, 2, 5), Japanese, Korean, Thai and Chinese
  one, the others two. In French 0 takes the first.
- `<!--server-->` becomes the server's name.
- `[dates]` holds how a date, a time and a span of time are written.
- No em or en dashes.

## Correcting a text

Change its line and run `cargo test -p libretrvd texts`. The tests name each key that a language lacks or has too many, each
place, tag or number of forms that differs from English, and each key that no page uses. Should a key be missing anyway, the page
shows it in English.

When the English of a text changes its meaning, change the other nine with it: no test can tell.

## Adding a language

1. Copy `en.txt` in `crates/libretrvd/src/texts` and translate it.
2. Add the language in `texts.rs` beside it: to `Language`, `ALL`, `tag`, `name`, `file` and, where it needs them, to the
   forms of a number and to how a number is written.
3. Add it to the numbers and dates in `texts/tests.rs`, to `docs/languages.md` and to `deploy/trvd.example.yaml`.

## A new page

Put its English words in `en.txt` and their translations in the other nine, and write no words in the code:

- `t!("signin.new_here")` is a text as HTML, and `t!("consent.signed_in_as", name = name)` one with a value. A string is escaped
  there, so do not escape it before; only an `Html`, made from texts and values that are escaped already, goes in as it is.
- `many!(count, "goals.took_part")` picks the form for a number and writes it.
- `say!` and `say_many!` give plain text, for mails and for what is escaped later.
- `texts::moment`, `texts::short_date`, `texts::span` and `texts::number` write times and numbers.
- A script gets its words with `for_script`, in the `data-words` of its tag.

Write whole sentences: a sentence put together from parts has the wrong word order in some language.
