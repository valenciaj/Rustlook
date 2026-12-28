# Traducciones con Weblate

[English version](TRANSLATIONS.md)

Cómo se configura la plataforma de traducción. Para traducir, mira [CONTRIBUTING.ES.md](../CONTRIBUTING.ES.md#traducir).

## Por qué Weblate

- Es software libre y trabaja directamente con los ficheros `.po` del repositorio.
- [Su alojamiento es gratuito](https://weblate.org/en/hosting/) para proyectos públicos de software libre.
- Se puede pedir a cada traductor que acepte antes el CLA, necesario para la licencia dual.
- El plan gratuito de Crowdin [excluye los proyectos con productos comerciales relacionados](https://crowdin.com/product/for-open-source),
  y Rustlook ofrece una licencia comercial.

## Configurarlo (una vez)

1. Regístrate en [hosted.weblate.org](https://hosted.weblate.org) con GitHub.
2. En [la página de alojamiento](https://hosted.weblate.org/hosting/), empieza por *Set up your
   libre project*. Sin un plan, Weblate no deja crear proyectos.
3. Crea el proyecto `Rustlook`, con la dirección del repositorio como sitio web.
4. Añade un componente: *From GitHub* > *Browse connected repositories*. Instala ahí la aplicación
   de GitHub de Weblate solo en este repositorio. Puede escribir en el repositorio y abrir pull
   requests.
5. Cambia los ajustes del componente como abajo e instala el complemento.
6. En la página del proyecto, elige *Request approval for Libre hosting*. Sin esa aprobación,
   Weblate borra el proyecto al acabar la prueba de 14 días.

Los ajustes se dan con su nombre en inglés:

| Ajuste | Valor |
|---|---|
| Repository branch | `main` |
| Push branch | Vacío: la elige la aplicación de GitHub |
| File format | gettext PO file |
| File mask | `crates/rustlook-i18n/po/*.po` |
| Template for new translations | `crates/rustlook-i18n/po/rustlook.pot` |
| Language filter | `^(?!es$)[^.]+$` |
| Source language | English |
| Translation license | GPL-3.0-or-later |
| Contributor license agreement | El texto de abajo |
| Add-ons | *Update PO files to match POT (msgmerge)* |

El filtro deja fuera el castellano porque se traduce junto con el código: si Weblate también
escribiera en `es.po`, habría conflictos.

Texto del acuerdo (en inglés, para que sirva a todos los traductores):

> I have read and accept the Rustlook CLA, version 1.0:
> https://github.com/valenciaj/Rustlook/blob/main/CLA.md
>
> My translations are published under the GPL-3.0-or-later, and the owner of the project may also
> distribute them under other licenses, including commercial ones.

## A partir de ahí

- Weblate abre un pull request con las traducciones nuevas. La CI comprueba los valores entre
  llaves; si pasa, fusiónalo.
- Cuando cambian los textos del código, `rustlook.pot` cambia con ellos y Weblate actualiza cada
  idioma.
- Cuando un idioma llega al 70 %, la compilación lo incluye. Añádelo entonces a
  `CFBundleLocalizations` en `data/Info.plist`, para los diálogos de macOS. La entrada de
  escritorio, el fichero de AppStream y el instalador de Windows tienen sus propios textos, que se
  traducen a mano.
