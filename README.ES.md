# Rustlook

[![Estado de la CI](https://github.com/valenciaj/Rustlook/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/valenciaj/Rustlook/actions/workflows/ci.yml)
[![Última versión](https://img.shields.io/github/v/release/valenciaj/Rustlook?label=versi%C3%B3n)](https://github.com/valenciaj/Rustlook/releases/latest)
[![Licencia: GPL-3.0-or-later](https://img.shields.io/badge/licencia-GPL--3.0--or--later-blue)](LICENSE)

[English version](README.md)

Cliente de correo, calendario y contactos libre para Linux, Windows y macOS, escrito en Rust con GTK4 + libadwaita.

Estado: las cuatro fases del [plan](PLAN.ES.md) están hechas.

![Vista de correo: carpetas y etiquetas, lista de mensajes y un mensaje abierto](docs/screenshots/mail-es.png)

| Calendario | Tareas | Tema oscuro |
|---|---|---|
| <img src="docs/screenshots/calendar-es.png" alt="Calendario con la agenda de los próximos días" width="260"> | <img src="docs/screenshots/tasks-es.png" alt="Lista de tareas con vencimiento y prioridad" width="260"> | <img src="docs/screenshots/dark-es.png" alt="Vista de correo con el tema oscuro" width="260"> |

## Índice

- [Qué hace](#qué-hace): [Leer y buscar correo](#leer-y-buscar-correo) · [Escribir y enviar](#escribir-y-enviar) · [Organizar la bandeja](#organizar-la-bandeja) · [Seguridad y privacidad](#seguridad-y-privacidad) · [Calendario, contactos, tareas y noticias](#calendario-contactos-tareas-y-noticias) · [La aplicación](#la-aplicación)
- [Instalar en Linux](#instalar-en-linux)
- [macOS (experimental)](#macos-experimental)
- [Windows (experimental)](#windows-experimental)
- [Uso rápido](#uso-rápido)
- [Guía de uso](#guía-de-uso): [Calendarios y contactos](#calendarios-y-contactos) · [Correo no deseado](#correo-no-deseado) · [Tareas](#tareas) · [Varios mensajes a la vez](#varios-mensajes-a-la-vez) · [Archivo](#archivo) · [Noticias (RSS y Atom)](#noticias-rss-y-atom) · [Atajos de teclado](#atajos-de-teclado) · [Firmar y cifrar (OpenPGP y S/MIME)](#firmar-y-cifrar-openpgp-y-smime) · [Conversaciones](#conversaciones) · [Etiquetas y carpetas virtuales](#etiquetas-y-carpetas-virtuales) · [Importar de Thunderbird y Outlook](#importar-de-thunderbird-y-outlook) · [Enviar más tarde y seguimiento](#enviar-más-tarde-y-seguimiento) · [Posponer mensajes](#posponer-mensajes) · [Abrir adjuntos](#abrir-adjuntos) · [Arrastrar y soltar](#arrastrar-y-soltar) · [Almacenamiento S3 para adjuntos y enlaces](#almacenamiento-s3-para-adjuntos-y-enlaces) · [Cuentas de Google y Microsoft](#cuentas-de-google-y-microsoft)

## Qué hace

### Leer y buscar correo

- **Cuentas**: varias IMAP/SMTP, Gmail y Outlook/Microsoft 365 (OAuth, sin guardar la
  contraseña), con bandeja unificada.
- **Sincronización** incremental, cada pocos minutos, con un botón y con correo nuevo al instante (IDLE).
- **Conversaciones**: lista agrupada por hilos, con vista anidada de las respuestas, también las tuyas.
- **Búsqueda** local en el texto completo de todo tu correo. `de:`, `para:`,
  `asunto:` y `cuerpo:` la acotan.
- **Correo HTML** sin JavaScript ni contenido remoto; tú decides si se cargan las imágenes remotas.
- **Adjuntos** que se abren con doble clic en tu programa por defecto, con aviso si son peligrosos,
  o se guardan.
- **Imprimir** mensajes o guardarlos como PDF.

| Conversaciones | Búsqueda |
|---|---|
| <img src="docs/screenshots/conversation-es.png" alt="Una conversación de cuatro mensajes, desplegada en la lista y en el lector" width="390"> | <img src="docs/screenshots/search-es.png" alt="Resultados de una búsqueda y el mensaje encontrado" width="390"> |

### Escribir y enviar

- **Responder** (a la dirección Reply-To si la hay), responder a todos y reenviar con adjuntos.
- **Formato**: negrita, cursiva, subrayado, tachado, listas, enlaces e imágenes en el texto; o texto
  sin formato.
- **Corrector ortográfico** al escribir, con varios idiomas a la vez y tu propio diccionario.
- **Destinatarios** que se completan con tus contactos, con CC y CCO.
- **Borradores** que se guardan solos, **firmas** por cuenta y **plantillas**.
- **Alias**: varias direcciones de envío por cuenta; las respuestas salen desde la que recibió el correo.
- **Enviar más tarde**, a la hora que elijas, y **deshacer el envío** durante unos segundos.
- **Seguimiento**: «recordarme si no contestan» en los días que elijas.
- **Adjuntos olvidados**: aviso si el mensaje menciona uno y no lleva ninguno.
- **Ficheros grandes** como enlaces, con tu propio almacenamiento S3.
- **Respuesta automática**, que en Google y Microsoft se aplica en el servidor.
- **Enlaces de correo** (`mailto:`) del navegador, que se abren en Rustlook: Preferencias >
  General > *Aplicación de correo por defecto*, o la configuración del sistema.

| Formato y ortografía | Enviar más tarde y seguimiento |
|---|---|
| <img src="docs/screenshots/compose-es.png" alt="Un mensaje con negrita, una lista y una palabra mal escrita subrayada" width="390"> | <img src="docs/screenshots/send-later-es.png" alt="Atajos, calendario y hora para programar un mensaje, y el recordatorio si no contestan" width="390"> |

### Organizar la bandeja

- **Carpetas**: crearlas, renombrarlas y borrarlas, con subcarpetas, y vaciar la papelera (clic
  derecho en una carpeta).
- **Etiquetas** de colores, con las teclas 1 a 9, guardadas en el servidor y compatibles con Thunderbird.
- **Carpetas virtuales**: búsquedas guardadas que siempre están al día.
- **Reglas** por remitente, destinatario o asunto: mover, etiquetar, marcar como leído, destacar o borrar.
- **Varios mensajes a la vez**: archivarlos, borrarlos, posponerlos, moverlos, etiquetarlos,
  destacarlos o marcarlos.
- **Arrastrar** mensajes a una carpeta, y ficheros al mensaje que escribes.
- **Posponer**: los mensajes salen de la bandeja y vuelven el día que elijas.
- **Archivo** en subcarpetas por año o mes, y archivado automático de lo antiguo.
- **Darse de baja** de boletines con un botón en el mensaje.
- **Importar** correo de Thunderbird (perfiles y mbox), Maildir y Outlook (PST).

| Varios mensajes a la vez | Posponer |
|---|---|
| <img src="docs/screenshots/selection-es.png" alt="Tres mensajes seleccionados y la barra con lo que se puede hacer con ellos" width="390"> | <img src="docs/screenshots/snooze-es.png" alt="Atajos y calendario para elegir cuándo vuelve un mensaje" width="390"> |

| Reglas | Darse de baja |
|---|---|
| <img src="docs/screenshots/rules-es.png" alt="Lista de reglas y el formulario para crear otra" width="390"> | <img src="docs/screenshots/unsubscribe-es.png" alt="Un boletín con el botón para darse de baja" width="390"> |

### Seguridad y privacidad

- **Datos cifrados en el equipo**: la base de datos usa SQLCipher, y las contraseñas y los tokens
  están en el llavero del sistema.
- **Firma y cifrado** con OpenPGP (PGP/MIME) y S/MIME, creando las claves o importando las tuyas.
- **Avisos** de phishing y de remitentes falsos, calculados en el equipo y sin enviar nada.
- **Filtro de correo no deseado** que aprende de lo que marcas, también en el equipo.
- **Almacenamiento propio compatible con S3** (opcional): copias cifradas de los adjuntos y enlaces
  a ficheros en vez de adjuntarlos, privados y con caducidad.

| Aviso de phishing | Claves para firmar y cifrar |
|---|---|
| <img src="docs/screenshots/phishing-es.png" alt="Aviso en un mensaje cuyo enlace abre un sitio distinto del que muestra" width="390"> | <img src="docs/screenshots/encryption-es.png" alt="Clave OpenPGP y certificado S/MIME de una cuenta en Preferencias" width="390"> |

### Calendario, contactos, tareas y noticias

- **Calendario**: vistas de agenda, semana y día junto al mes, varios calendarios, eventos de día
  completo y repeticiones.
- **Avisos** antes de cada evento, con la antelación que elijas en cada uno.
- **Invitaciones a reuniones**: respóndelas desde el mensaje e invita a otros a tus eventos.
- **Contactos**: libreta con búsqueda, varios correos y teléfonos, y notas.
- **Grupos de contactos**: escribe el nombre de un grupo como destinatario y el mensaje va a todos
  sus miembros. Se guardan solo en este equipo; no se sincronizan.
- **Tareas**: fecha límite, prioridad, progreso y avisos; las que vencen salen en la agenda. Se
  sincronizan por CalDAV (VTODO).
- **Noticias**: suscripciones RSS, Atom y JSON Feed, en carpetas, con destacadas e importación y
  exportación OPML.
- **Sincronización en los dos sentidos** de calendario y contactos con CalDAV/CardDAV (Nextcloud,
  Radicale, Fastmail, iCloud…), Google Calendar y Contactos, y Microsoft 365.

| Vista de semana | Invitación a una reunión |
|---|---|
| <img src="docs/screenshots/week-es.png" alt="Calendario con los eventos de la semana" width="390"> | <img src="docs/screenshots/invitation-es.png" alt="Invitación en un mensaje, con botones para aceptar, quizá o rechazar" width="390"> |

| Contactos | Noticias |
|---|---|
| <img src="docs/screenshots/contacts-es.png" alt="Libreta con un contacto abierto" width="390"> | <img src="docs/screenshots/news-es.png" alt="Lista de noticias y el resumen de una de ellas" width="390"> |

### La aplicación

- **A tu gusto**: tema claro u oscuro, densidad, letra y tamaño, y tres distribuciones de los
  paneles del correo.
- **Atajos de teclado** para las órdenes habituales, que puedes cambiar.
- **Avisos** de correo nuevo, eventos, tareas, noticias y recordatorios.
- **Todos los ajustes** están en Preferencias, y también en un fichero de texto.
- **Funciona sin conexión** y sigue abierta en segundo plano al cerrar la ventana, para que
  lleguen los avisos (Menú > Salir la termina).
- **API REST** local para casi todo lo que hace la aplicación, documentada con OpenAPI 3.2 y con
  tokens para usarla desde otros equipos: mira la [guía](docs/API.ES.md).
- **Desde la terminal**: importar correo, gestionar los tokens de la API y ver la configuración.
- **Idiomas**: castellano e inglés, según el idioma del sistema.
- **Linux, Windows y macOS**, con paquetes para las principales distribuciones de Linux.

| Apariencia | Atajos de teclado |
|---|---|
| <img src="docs/screenshots/appearance-es.png" alt="Tema, densidad y letra en Preferencias" width="390"> | <img src="docs/screenshots/keyboard-es.png" alt="Lista de órdenes con sus teclas en Preferencias" width="390"> |

## Instalar en Linux

Descarga el paquete de tu sistema de
[Releases](https://github.com/valenciaj/Rustlook/releases) e instálalo (PC de 64 bits; hasta la
versión 0.3.0 solo hay `.deb`):

| Sistema | Orden |
|---|---|
| Ubuntu 24.04 o posterior, Debian 13 | `sudo apt install ./rustlook_<versión>-1_amd64.deb` |
| Fedora 43 o posterior | `sudo dnf install ./rustlook-<versión>-1.x86_64.rpm` |
| Arch Linux | `sudo pacman -U rustlook-<versión>-1-x86_64.pkg.tar.zst` |
| Cualquiera, con Flatpak y [Flathub](https://flathub.org/es/setup) | `flatpak install Rustlook-<versión>-x86_64.flatpak` |
| Cualquiera, con Snap | `sudo snap install --dangerous rustlook_<versión>_amd64.snap` |
| Cualquiera con glibc 2.39 o posterior, sin instalarlo | `chmod +x Rustlook-<versión>-x86_64.AppImage && ./Rustlook-<versión>-x86_64.AppImage` |

- **Snap**: si no puede abrir el llavero, ejecuta
  `sudo snap connect rustlook:password-manager-service`.
- **Flatpak y Snap** están aislados del sistema. Guardan su propio correo y sus ajustes, aparte de
  los de los demás paquetes, y no pueden importar ficheros de Outlook (PST).
- **AppImage**: muestra el correo HTML sin el aislamiento de WebKit, que necesita un paquete
  instalado. El correo sigue sin JavaScript y sin contenido remoto. No puede ser la aplicación de
  correo por defecto.

Para generar el `.deb` tú mismo:

```
sudo apt install libgtk-4-dev libadwaita-1-dev libwebkitgtk-6.0-dev libssl-dev pkg-config
cargo install cargo-deb
cargo deb -p rustlook        # deja el paquete en target/debian/
```

Los demás formatos: `cargo generate-rpm -p crates/rustlook-app`, `makepkg` en `data/arch`,
`flatpak-builder` con `data/flatpak`, `snapcraft` y `scripts/appimage.sh`. Los pasos exactos están en
[linux.yml](.github/workflows/linux.yml).

Para publicar una versión: sube la versión en `Cargo.toml`, añade la entrada en
`data/debian/changelog` y en el metainfo, y crea la etiqueta `vX.Y.Z` (con
`git push origin vX.Y.Z` o desde GitHub > Releases > *Draft a new release*).
La CI adjunta a la Release los instaladores de Linux, Windows y macOS.

## macOS (experimental)

Descarga el `.dmg` de [Releases](https://github.com/valenciaj/Rustlook/releases), ábrelo y arrastra
Rustlook a Aplicaciones. Está compilado para Intel; en Apple Silicon necesita Rosetta.

La app no está firmada con una cuenta de desarrollador de Apple, así que macOS la bloquea la primera
vez: intenta abrirla, ve a Ajustes del Sistema > Privacidad y seguridad y pulsa *Abrir igualmente*.

Los correos HTML se ven con el visor web del propio sistema (WKWebView). Las contraseñas y la clave
de la base de datos se guardan en el Llavero. Para compilarla tú, sigue los pasos de
[macos.yml](.github/workflows/macos.yml).

## Windows (experimental)

Descarga el instalador, `rustlook_<versión>_x64-setup.exe`, de
[Releases](https://github.com/valenciaj/Rustlook/releases). Instala solo para tu usuario, sin permisos
de administrador. No está firmado, así que Windows puede mostrar un aviso. Al desinstalar se conservan
tu correo, en `%LOCALAPPDATA%\valenciaj\rustlook`, y tu configuración, en
`%APPDATA%\valenciaj\rustlook`.

Para compilarlo, desde una terminal UCRT64 de [MSYS2](https://www.msys2.org):

```sh
pacman -S --needed git mingw-w64-ucrt-x86_64-{rust,gcc,pkgconf,openssl,gtk4,libadwaita,adwaita-icon-theme,librsvg,gnupg,libpst,nsis}
export OPENSSL_DIR="$(cygpath -m "$MINGW_PREFIX")" OPENSSL_STATIC=0
cargo build --release -p rustlook
scripts/windows-bundle.sh   # target/windows/rustlook/bin/rustlook.exe
scripts/windows-installer.sh   # target/windows/rustlook_<version>_x64-setup.exe
```

Los correos HTML se ven con [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/), que
viene con Windows 11 y casi todos los Windows 10. Sin él, se ven como texto. Las contraseñas y la
clave de la base de datos se guardan cifradas para tu usuario de Windows (DPAPI).

## Uso rápido

```
rustlook                     # abre la aplicación
rustlook token new <nombre>  # crea un token para la API (modo red)
rustlook token list
rustlook token delete <id>
rustlook config              # muestra la configuración
```

El idioma es el del sistema. Para probar otro: `LANGUAGE=en rustlook`.

Configuración en `~/.config/rustlook/config.toml` (también desde Menú > Preferencias):

```toml
[api]
enabled = true
network = false      # true: escucha en `bind` y exige token
bind = "0.0.0.0"
port = 8765

[mail]
sync_minutes = 5     # 0: solo a mano
idle = true          # correo nuevo al instante
page_size = 200
[view]
layout = "vertical" # classic (lista arriba, mensaje debajo), wide o vertical (3 columnas)
[reading]
mark_read_on_open = true
prefer_html = true
remote_images = false
phishing_warnings = true
[compose]
autosave_seconds = 30
suggestions = 6
user_agent = true    # cabecera `User-Agent: Rustlook/<versión>` en lo que envías
format = "auto"      # auto (HTML solo si hay formato), html o plain (texto plano)
attachment_reminder = true  # avisar si el mensaje menciona un adjunto y no lleva ninguno
attachment_words = "attach, attached, …, adjunt*"  # `*`: cualquier final; vacío: las originales
[spelling]
enabled = true
languages = []       # p. ej. ["es_ES", "en_US"]; vacío: el idioma del sistema
words = []           # tu diccionario
[notifications]
enabled = true
only_when_inactive = true
[background]
keep_running = true  # cerrar la ventana no termina Rustlook, para que lleguen los avisos
[calendar]
sync_minutes = 5
agenda_days = 7
view = "agenda"      # agenda, week (semana) o day (día): la última usada
week_start = "monday" # monday (lunes), saturday (sábado) o sunday (domingo)
day_start_hour = 8   # primera hora a la vista en las vistas de día y semana
reminders = true             # avisar antes de los eventos
default_reminder = true      # también los que no tienen aviso propio
reminder_minutes = 15
all_day_reminder_hour = 9    # el mismo día
[autoreply]
repeat_days = 4
[send_later]
undo_seconds = 0     # segundos para deshacer un envío (0: sale al momento)
morning_hour = 8     # «mañana por la mañana» y «el lunes»
afternoon_hour = 16  # «esta tarde»
max_attempts = 5
notify = true
[follow_up]
default_days = 3
flag_when_due = true # estrella en Enviados al vencer sin respuesta
notify = true
keep_done_days = 30
[snooze]
mark_unread = true   # al volver
notify = true
[keyboard.shortcuts]   # solo los que cambies; "" deja la orden sin tecla
mail-reply = "r"
```

Todo se puede cambiar desde Preferencias > General y se aplica al momento, salvo la API
(al reiniciar).

## Guía de uso

### Calendarios y contactos

En Preferencias > Calendarios y contactos:

- **Cualquier servidor CalDAV/CardDAV**: dirección, usuario y contraseña (en iCloud,
  una contraseña de aplicación).
- **Google o Microsoft 365**: botón «Enlazar» junto a la cuenta de correo. Usa la misma
  sesión, sin pedir nada más.

Se sincroniza al abrir Rustlook, cada cinco minutos y con el botón de la vista. Si algo
cambia aquí y en el servidor a la vez, se queda la versión del servidor.

### Correo no deseado

El filtro aprende de lo que marcas: «Es spam» (botón o tecla J) lo lleva a Correo no
deseado y «No es spam» (Mayús+J) lo devuelve a la bandeja de entrada. Mover mensajes a
mano a o desde esa carpeta también le enseña. Cuando ha visto bastantes de cada tipo
(10 por defecto), aparta solo el correo nuevo que lo parece. Nunca aparta lo que llega
de tus contactos y respeta lo que ya marcaste. Los ajustes están en Preferencias >
General > Correo no deseado.

### Tareas

En la pestaña Tareas (Ctrl+4) escribe arriba y pulsa Intro para añadir una; el botón +
abre el detalle (fecha límite, prioridad, estado, notas). La casilla la marca como hecha.
Desde el calendario, el botón ✓ crea una tarea para el día elegido.

Las tareas viven en un calendario, como en CalDAV: las de un calendario de Nextcloud,
Radicale, Fastmail o iCloud se sincronizan en los dos sentidos. Google y Microsoft no
guardan tareas en el calendario, así que esas se quedan en este equipo. Los ajustes
(orden, mostrar las hechas, avisos, borrar las hechas antiguas…) están en
Preferencias > Tareas.

### Varios mensajes a la vez

- **Seleccionar**: Ctrl+clic añade mensajes de uno en uno, Mayús+clic un rango y Ctrl+A toda
  la lista. El botón ✓ de encima de la lista (o X) muestra casillas, para elegir sin teclado.
- **Actuar**: bajo la lista aparece una barra para archivar, borrar, marcar como no deseado,
  mover, etiquetar, marcar como leído o destacar. Las teclas de siempre también valen para
  toda la selección.
- **Arrastrar** cualquiera de ellos a una carpeta de la barra lateral los mueve todos.
- **Salir**: Esc.

Al seleccionar una conversación se seleccionan todos sus mensajes de la lista. Se pueden
seleccionar juntos mensajes de varias cuentas, pero solo moverlos a una carpeta si son de la
misma. Borrar desde la Papelera es definitivo, así que pregunta antes. En la API:
`POST /v1/messages/batch`.

### Archivo

«Archivar» lleva el mensaje a la carpeta de archivo de su cuenta; por defecto, a una
subcarpeta por año (`Archive/2025`), o por año y mes, como Thunderbird. Las subcarpetas
que falten se crean solas. El archivado automático mueve, al sincronizar, lo que tenga más
de N días (180 por defecto) de la bandeja de entrada y, si quieres, de Enviados y de tus
carpetas; deja los no leídos y los destacados. Está apagado por defecto. Todo en
Preferencias > General > Archivo, con un botón para archivar ya.

### Noticias (RSS y Atom)

En la pestaña Noticias (Ctrl+5), como en Thunderbird:

- **Suscribirse** con el botón +: vale la dirección del canal (RSS, Atom o JSON Feed) o
  la de una web que lo anuncie. Cada canal puede ir en una carpeta.
- **Leer** el resumen que trae el canal (sin JavaScript) o la página web (tecla W).
  S destaca, U marca como no leída, Supr borra e Intro abre en el navegador.
- **Importar y exportar** la lista de canales en OPML (menú de la barra lateral).
- Se comprueba al arrancar y cada 100 minutos; cada canal puede tener los suyos o
  estar en pausa (botón de propiedades). Los ajustes están en Preferencias > Noticias.

### Atajos de teclado

Preferencias > Teclado muestra todas las órdenes con su tecla. Pulsa una para cambiarla; se
aplica al momento. Si otra orden ya usa esa tecla, Rustlook pregunta antes de reemplazarla.
Cada cambio se deshace con su flecha, o todos con «Restaurar todo».

| Dónde | Teclas de serie |
| --- | --- |
| Toda la ventana | Ctrl+1 a Ctrl+5 vistas, Ctrl+N nuevo, F5 sincronizar, Ctrl+F buscar, Ctrl+, preferencias, Ctrl+Q salir |
| Correo | Ctrl+R responder, Ctrl+Mayús+R responder a todos, Ctrl+L reenviar, Ctrl+P imprimir, A archivar, B posponer, Supr borrar, M leído/no leído, S destacar, J es spam, Mayús+J no es spam, 1 a 9 etiquetas, 0 sin etiquetas, X seleccionar |
| Noticias | S destacar, U no leída, W página web, Intro navegador, Supr borrar |
| Redactar | Ctrl+Intro enviar, Ctrl+Mayús+A adjuntar, Ctrl+B negrita, Ctrl+I cursiva, Ctrl+U subrayado, Ctrl+K enlace |

Las teclas sin Ctrl ni Alt solo funcionan con el foco en la lista de mensajes o de noticias.

### Firmar y cifrar (OpenPGP y S/MIME)

En Preferencias > Cifrado:

- **Crear** una clave OpenPGP o un certificado S/MIME autofirmado para cada cuenta, o
  **importar** los que ya tengas (`.asc`, `.pem`, `.p12`/`.pfx`). La parte secreta se
  guarda en el llavero de GNOME.
- **Claves de contactos**: importa su clave pública para poder cifrarles. Los
  certificados S/MIME se guardan solos al recibir un correo firmado.
- **Por cuenta**: sistema (OpenPGP o S/MIME), qué clave usar y si se firma o cifra
  siempre.

Al redactar, los botones del lápiz y del candado firman y cifran. Para cifrar hace falta
la clave de todos los destinatarios. Al leer, una franja dice si el mensaje venía
cifrado y si la firma es válida. Interopera con GnuPG/Thunderbird y con OpenSSL.

### Conversaciones

La lista muestra una fila por hilo, con el número de mensajes; al pulsarla se abre el
primero sin leer. La flecha de la izquierda despliega el hilo como árbol de respuestas
(vista anidada). En el lector, una tira con toda la conversación, incluidas tus
respuestas de Enviados, permite saltar de un mensaje a otro.

En Preferencias > General > Conversaciones: agrupar o no, vista anidada, hilos
desplegados al abrir, agrupar también por asunto («Re: Informe» con «Informe»), incluir
otras carpetas y el orden. En la API: `GET /v1/folders/{id}/threads` y
`GET /v1/messages/{id}/thread`.

### Etiquetas y carpetas virtuales

- **Etiquetas**: el botón del marcador en un mensaje abierto, o las teclas 1 a 9 (0 las
  quita todas). Se guardan en el servidor como palabras clave IMAP, así que se ven en
  Thunderbird y en otros equipos; las cinco de serie son las mismas de Thunderbird.
- **Carpetas virtuales**: búsquedas guardadas que aparecen en la barra lateral. Se crean
  desde la lupa de la lista (botón «Guardar como carpeta virtual») o en Preferencias >
  Etiquetas. Combinan texto, cuenta, etiqueta, no leídos, destacados, adjuntos y fecha.
- En cualquier búsqueda, `de:`, `para:`, `asunto:` y `cuerpo:` limitan un término a ese
  campo (p. ej. `de:acme asunto:factura`). También valen en inglés: `from:`, `to:`,
  `subject:` y `body:`.

### Importar de Thunderbird y Outlook

Menú > Importar correo… (o Preferencias > Importar). Rustlook encuentra solo los
perfiles de Thunderbird (también Snap y Flatpak); además acepta ficheros mbox, carpetas
con mbox o Maildir y ficheros PST/OST de Outlook. Eliges la cuenta y los mensajes se
suben a ella bajo la carpeta «Importado», con el mismo árbol de carpetas, su fecha,
leído/destacado/respondido y las etiquetas de Thunderbird. Lo que ya está en la cuenta
no se duplica, así que se puede repetir. Para PST hace falta `readpst`
(`sudo apt install pst-utils`). Desde la terminal:

```sh
rustlook import thunderbird ~/.thunderbird/abcd.default-release ana@ejemplo.es
rustlook import pst ~/Documentos/Outlook.pst ana@ejemplo.es
```

### Enviar más tarde y seguimiento

- En el redactor, el **botón del reloj**: atajos («Dentro de una hora», «Esta tarde»,
  «Mañana por la mañana», «El lunes por la mañana») o fecha y hora a mano. «Enviar» pasa
  a «Programar».
- **Recordarme si no contestan**: si en N días no llega respuesta, avisa y marca con
  estrella el mensaje en Enviados. Se quita solo al llegar la respuesta.
- **Deshacer el envío**: con Preferencias > Envío > «Deshacer el envío» a más de 0 s, el
  mensaje espera esos segundos y el aviso trae un botón «Deshacer».
- Menú > **Programados y seguimiento**: enviar ya, editar o cancelar lo programado, y
  posponer o quitar recordatorios.
- Los programados salen **con Rustlook abierto**; si estaba cerrado a esa hora, salen al
  abrirlo. Si falla, se reintenta a los 1, 2, 4… minutos y después avisa.

### Posponer mensajes

El botón del reloj de un mensaje abierto, o la tecla B, lo esconde hasta el día y la hora que
elijas; también sirve con varios seleccionados. Entonces vuelve arriba en su carpeta, sin leer y
con un aviso (las dos cosas se pueden quitar en Preferencias > General > Mensajes pospuestos).

Mientras tanto está en «Pospuestos», en la barra lateral, donde puedes cambiar la fecha o hacer
que vuelva, y las búsquedas y etiquetas lo siguen encontrando. Solo se pospone en este Rustlook:
en el servidor el mensaje no se mueve, así que otros programas lo siguen mostrando. Los mensajes
vuelven mientras Rustlook está abierto; si estaba cerrado, al abrirlo. En la API:
`PUT /v1/messages/{id}/snooze`.

### Abrir adjuntos

Haz doble clic en un adjunto (o pulsa Intro sobre él) para abrirlo con el programa por defecto de
tu sistema. El botón de al lado lo guarda.

- **Ficheros peligrosos**: Rustlook pregunta antes si el fichero puede ejecutar código: programas,
  scripts, instaladores, accesos directos, imágenes de disco y documentos de Office con macros.
  Mira también el contenido, no solo el nombre.
- **Se abre una copia de solo lectura**, en `~/.cache/rustlook` en Linux, que se borra al salir de
  Rustlook. Para editar un fichero y conservar los cambios, guárdalo primero.

### Arrastrar y soltar

- **Mensajes a una carpeta**: arrastra uno desde la lista hasta una carpeta de la barra lateral, que
  se resalta si se pueden mover ahí (solo dentro de la misma cuenta). Una conversación lleva todos
  sus mensajes de la lista, y un mensaje seleccionado, toda la selección.
- **Ficheros a un mensaje**: suéltalos en cualquier parte del mensaje que escribes para adjuntarlos.
  Las carpetas no se pueden adjuntar: comprímelas antes.

### Almacenamiento S3 para adjuntos y enlaces

En Preferencias > Almacenamiento puedes conectar un bucket de Amazon S3, MinIO, Cloudflare R2,
Backblaze B2 o cualquier otro servicio compatible. Créalo **privado**; Rustlook necesita una
clave que pueda leer, escribir y borrar en él. «Comprobar» prueba los ajustes antes de
guardarlos. La clave secreta se guarda en el llavero.

- **Enlaces a ficheros**: al redactar, el botón del enlace sube un fichero (hasta 5 GB) y escribe
  su dirección en el mensaje. Al adjuntar algo grande (10 MB por defecto), Rustlook ofrece
  enviarlo como enlace.
- Los **enlaces privados** van firmados: el bucket sigue cerrado y el enlace caduca, como máximo a
  los 7 días (límite de S3). Los días cuentan desde el envío, también en borradores y mensajes
  programados. Hasta entonces, quien tenga el enlace puede descargar el fichero.
- Los **enlaces públicos** no caducan, pero tienes que permitir que cualquiera lea la carpeta
  `shared` del bucket, o servirla desde un dominio tuyo.
- **Adjuntos de tu correo** (apagado por defecto): se suben en segundo plano. Si apagas «Guardar
  una copia en este equipo» no ocupan espacio y se descargan al guardarlos; si ya no están en el
  bucket, se piden al servidor de correo.
- **De vuelta a este equipo**: «Traer» descarga los adjuntos que están solo en el bucket y vuelve
  a encender la copia local.
- **Cambiar a otro bucket**: escribe sus datos en Servidor y pulsa «Copiar y cambiar». Se copian
  los adjuntos y los ficheros compartidos, y los ajustes solo cambian cuando está todo. Si se
  interrumpe, púlsalo otra vez para seguir. El bucket antiguo se queda como estaba: consérvalo
  hasta que caduquen los enlaces que ya has enviado, porque siguen apuntando a él.
- **Ficheros compartidos**: la lista del final de la página permite copiar un enlace nuevo o
  borrar el fichero, lo que anula sus enlaces.

**Qué va cifrado.** Los adjuntos de tu correo se cifran en este equipo antes de subirlos
(AES-256-GCM), con una clave guardada en la base de datos cifrada de Rustlook. Quien gestione el
almacenamiento solo ve cuántos hay y su tamaño. Los que subieron versiones anteriores se sustituyen
por copias cifradas en la siguiente subida; si el bucket guarda versiones antiguas de sus objetos,
conserva las anteriores. Sin la base de datos no se pueden abrir, pero los originales siguen
en el servidor de correo si estaban allí. Se puede apagar con «Cifrar antes de subir».

**Los ficheros enviados como enlace no van cifrados**: quien gestione el almacenamiento, o tenga el
enlace, puede leerlos, aunque el mensaje vaya cifrado con OpenPGP o S/MIME. El redactor lo avisa y,
si el mensaje va a ir cifrado, propone adjuntar el fichero. En la API: `/v1/storage` (también
`/restore` y `/move`) y `/v1/shared-files`.

### Cuentas de Google y Microsoft

Gmail y Outlook/Microsoft 365 entran con OAuth 2.0 (inicio de sesión en el navegador,
sin guardar la contraseña). Hace falta el client ID de una aplicación registrada en cada
proveedor, en Preferencias > Cuentas en la nube o en el fichero:

```toml
[oauth.google]       # Google Cloud: "Aplicación de escritorio", API de Gmail activada
client_id = "…apps.googleusercontent.com"   # API de Gmail, Calendar y CardDAV
client_secret = "…"  # Google lo pide también en apps de escritorio
[oauth.microsoft]    # Microsoft Entra: cliente público, redirección http://localhost
client_id = "…"      # permisos IMAP.AccessAsUser.All, SMTP.Send, offline_access y
                     # MailboxSettings.ReadWrite, Calendars.ReadWrite y
                     # Contacts.ReadWrite (Graph)
```

Las cuentas autorizadas antes de que Rustlook pidiera calendario y contactos tienen que
volver a autorizarse (Cuentas > editar > Volver a autorizar).

Al compilar se pueden incluir unos por defecto con `RUSTLOOK_GOOGLE_CLIENT_ID`,
`RUSTLOOK_GOOGLE_CLIENT_SECRET` y `RUSTLOOK_MICROSOFT_CLIENT_ID`.

Hay una [guía de la API](docs/API.ES.md) con ejemplos. Su referencia es [`crates/rustlook-api/openapi/rustlook.yaml`](crates/rustlook-api/openapi/rustlook.yaml) (OpenAPI 3.2), que también se sirve en `/openapi.yaml`.

Licencia: [GPL-3.0-or-later](LICENSE). Licencia comercial disponible: ver [LICENSING.ES.md](LICENSING.ES.md).
