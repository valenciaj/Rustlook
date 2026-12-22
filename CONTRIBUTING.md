# Contributing to Rustlook

[Versión en castellano](CONTRIBUTING.ES.md)

1. Read and accept the [CLA](CLA.md) (mandatory for the dual license).
2. Create a branch, make signed-off commits (`git commit -s`) and open a pull request.
3. Before submitting: `cargo fmt --all`, `cargo clippy --workspace --all-targets`, `LC_ALL=C.UTF-8 cargo test --workspace`.

## Languages

- Code, comments, commits and documentation are written in English.
- Every Markdown file has a Spanish copy ending in `.ES.md`. Update both together.
- Texts shown to the user go through `rustlook-i18n`: `tr("Save")`, or
  `trf!("{n} new messages", n = n)` if they carry values. Add the translation to
  `crates/rustlook-i18n/po/es.po`; a test fails if any is missing or left over.
- Log messages (`tracing`) are not translated.
