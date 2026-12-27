# Contributing to Rustlook

[Versión en castellano](CONTRIBUTING.ES.md)

1. Read and accept the [CLA](CLA.md) (mandatory for the dual license).
2. Create a branch, make signed-off commits (`git commit -s`) and open a pull request.
3. Before submitting: `cargo fmt --all`, `cargo clippy --workspace --all-targets`, `LC_ALL=C.UTF-8 cargo test --workspace`.

Only here to translate? Go to [Translating](#translating): you do not need to program.

## Languages

- Code, comments, commits and documentation are written in English.
- Every Markdown file has a Spanish copy ending in `.ES.md`. Update both together.
- Texts shown to the user go through `rustlook-i18n`: `tr("Save")`, or
  `trf!("{n} new messages", n = n)` if they carry values. Add the translation to
  `crates/rustlook-i18n/po/es.po`; a test fails if any is missing or left over. Then update the
  translators' template with `UPDATE_POT=1 cargo test -p rustlook-i18n`. If `rustlook.pot` has
  conflicts in a merge, solve them with that command too. Leave the other languages alone: their
  translators update them.
- Log messages (`tracing`) are not translated.

## Translating

Rustlook is written in English and translated with gettext, with one file per language in
`crates/rustlook-i18n/po/`. Spanish is kept complete along with the code. Any other language is
welcome, even if it is not finished: a text without a translation is shown in English.

**On the web.** The project is going to be on [Weblate](https://weblate.org), where you translate
in the browser without installing anything, and Weblate sends the pull requests. It is not open
yet; the link will be here.

**With a file.** You can do this today:

1. Copy `crates/rustlook-i18n/po/rustlook.pot` to `<language>.po` in the same folder: `fr.po`,
   `pt_BR.po`, `zh_Hans.po`. If the file already exists, continue it.
2. Translate it with [Poedit](https://poedit.net) or any editor of `.po` files.
3. Open a pull request with the file, with the line that accepts the [CLA](CLA.md). Nothing else
   has to be changed: the build finds the file by itself.

Things to know:

- Keep what is in braces as it is: `{n}`, `{name}`, `{}`. You can move it within the sentence. A
  test checks it.
- There are no plural forms. If your language needs them, look for a neutral wording, such as
  "Messages: {n}".
- A translation marked as *fuzzy* or *needs editing* is not used until someone reviews it.
- If you used machine translation, mark what you have not reviewed as *needs editing*.
- A language reaches the users when 70% of it is translated. To see it before:
  `RUSTLOOK_ALL_LANGUAGES=1 LANGUAGE=fr cargo run -p rustlook`.

**License.** Translations are contributions like any other, so the [CLA](CLA.md) covers them: they
are published under the GPL, and also under the commercial license of the [dual
license](LICENSING.md). On Weblate you accept it once, before your first translation.

Maintainers: the setup of Weblate is in [docs/TRANSLATIONS.md](docs/TRANSLATIONS.md).
