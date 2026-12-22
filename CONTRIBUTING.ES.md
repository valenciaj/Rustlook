# Contribuir a Rustlook

[English version](CONTRIBUTING.md)

1. Lee y acepta el [CLA](CLA.ES.md) (obligatorio para la licencia dual).
2. Crea una rama, haz commits firmados (`git commit -s`) y abre un pull request.
3. Antes de enviar: `cargo fmt --all`, `cargo clippy --workspace --all-targets`, `LC_ALL=C.UTF-8 cargo test --workspace`.

## Idiomas

- El código, los comentarios, los commits y la documentación se escriben en inglés.
- Cada Markdown tiene su copia en castellano acabada en `.ES.md`. Actualiza las dos a la vez.
- Los textos que ve el usuario pasan por `rustlook-i18n`: `tr("Save")`, o
  `trf!("{n} new messages", n = n)` si llevan valores. Añade la traducción a
  `crates/rustlook-i18n/po/es.po`; un test falla si falta o sobra alguna.
- Los mensajes de registro (`tracing`) no se traducen.
