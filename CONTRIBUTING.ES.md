# Contribuir a Rustlook

[English version](CONTRIBUTING.md)

1. Lee y acepta el [CLA](CLA.ES.md) (obligatorio para la licencia dual).
2. Crea una rama, haz commits firmados (`git commit -s`) y abre un pull request.
3. Antes de enviar: `cargo fmt --all`, `cargo clippy --workspace --all-targets`, `LC_ALL=C.UTF-8 cargo test --workspace`.

¿Solo quieres traducir? Ve a [Traducir](#traducir): no hace falta programar.

## Idiomas

- El código, los comentarios, los commits y la documentación se escriben en inglés.
- Cada Markdown tiene su copia en castellano acabada en `.ES.md`. Actualiza las dos a la vez.
- Los textos que ve el usuario pasan por `rustlook-i18n`: `tr("Save")`, o
  `trf!("{n} new messages", n = n)` si llevan valores. Añade la traducción a
  `crates/rustlook-i18n/po/es.po`; un test falla si falta o sobra alguna. Después actualiza la
  plantilla de los traductores con `UPDATE_POT=1 cargo test -p rustlook-i18n`. Si `rustlook.pot`
  tiene conflictos en una fusión, resuélvelos también con esa orden. No toques los demás idiomas:
  los actualizan sus traductores.
- Los mensajes de registro (`tracing`) no se traducen.

## Traducir

Rustlook se escribe en inglés y se traduce con gettext, con un fichero por idioma en
`crates/rustlook-i18n/po/`. El castellano se mantiene completo junto con el código. Cualquier otro
idioma es bienvenido, aunque no esté terminado: un texto sin traducir sale en inglés.

**En la web.** El proyecto va a estar en [Weblate](https://weblate.org), donde se traduce en el
navegador sin instalar nada, y Weblate envía los pull requests. Aún no está abierto; el enlace
estará aquí.

**Con un fichero.** Se puede hacer ya:

1. Copia `crates/rustlook-i18n/po/rustlook.pot` a `<idioma>.po` en la misma carpeta: `fr.po`,
   `pt_BR.po`, `zh_Hans.po`. Si el fichero ya existe, continúalo.
2. Tradúcelo con [Poedit](https://poedit.net) o cualquier editor de ficheros `.po`.
3. Abre un pull request con el fichero y la línea que acepta el [CLA](CLA.ES.md). No hay que
   cambiar nada más: la compilación encuentra el fichero sola.

Conviene saber:

- Deja como está lo que va entre llaves: `{n}`, `{name}`, `{}`. Puedes moverlo dentro de la frase.
  Un test lo comprueba.
- No hay formas de plural. Si tu idioma las necesita, busca una redacción neutra, como
  «Mensajes: {n}».
- Una traducción marcada como *fuzzy* o *necesita edición* no se usa hasta que alguien la revisa.
- Si has usado traducción automática, marca como *necesita edición* lo que no hayas revisado.
- Un idioma llega a los usuarios cuando tiene traducido el 70 %. Para verlo antes:
  `RUSTLOOK_ALL_LANGUAGES=1 LANGUAGE=fr cargo run -p rustlook`.

**Licencia.** Las traducciones son contribuciones como las demás, así que las cubre el
[CLA](CLA.ES.md): se publican con la GPL y también con la licencia comercial de la [licencia
dual](LICENSING.ES.md). En Weblate se acepta una vez, antes de la primera traducción.

Para quien mantiene el proyecto: la configuración de Weblate está en
[docs/TRANSLATIONS.ES.md](docs/TRANSLATIONS.ES.md).
