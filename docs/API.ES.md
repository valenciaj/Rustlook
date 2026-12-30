# API REST

[English version](API.md)

Casi todo lo que Rustlook hace con tu correo, calendarios, contactos, tareas, notas y noticias
se puede hacer también desde otros programas. Esta es una guía para empezar. La referencia completa,
con todos los campos, es
[`crates/rustlook-api/openapi/rustlook.yaml`](../crates/rustlook-api/openapi/rustlook.yaml)
(OpenAPI 3.2), que también se sirve en `/openapi.yaml`.

## Primeros pasos

La API funciona mientras Rustlook está abierto, en `http://127.0.0.1:8765`:

```sh
curl http://127.0.0.1:8765/health
# {"status":"ok","version":"0.6.1"}
curl http://127.0.0.1:8765/v1/accounts
```

De serie solo se puede usar desde este ordenador y no pide token. Para usarla desde otros, activa
*Preferencias > API REST > Acceso desde la red* y crea un token ahí, o con
`rustlook token new <nombre>`:

```sh
curl -H "Authorization: Bearer rl_…" http://192.168.1.10:8765/v1/accounts
```

Sin token se rechazan las peticiones de páginas web y extensiones del navegador, y las que llegan al
ordenador por un nombre que no sea `localhost`, `127.0.0.1` o `[::1]`. Si necesitas alguna de ellas,
por ejemplo detrás de un proxy, envía un token.

Es HTTP sin cifrar: fuera de una red de confianza, ponla detrás de una VPN o de un proxy HTTPS.

## Convenciones

- Los cuerpos son JSON, las fechas RFC 3339 (`2027-01-14T09:00:00Z`) y los ficheros van en base64.
- Los errores son siempre `{"error": "…"}`:

| Código | Significado |
|---|---|
| 400 | JSON mal escrito, faltan campos o un parámetro no se entiende |
| 401 | Falta el token o no es válido (solo con acceso desde la red) |
| 403 | Sin token, viene de una página web o usa otro nombre de equipo (solo con acceso local) |
| 404 | No existe |
| 409 | Ya existe |
| 422 | Se entiende, pero no se puede hacer |
| 502 | Ha fallado el servidor de correo, de calendario, de almacenamiento o de traducción |

- Las listas de mensajes admiten `limit` (hasta 500) y, por carpeta, `offset`.

## Qué cubre

| Área | Rutas (bajo `/v1`) |
|---|---|
| Ajustes, tokens, copias de seguridad | `/settings`, `/tokens`, `/backups` |
| Cuentas | `/accounts`, `/oauth/sign-in`, y por cuenta: `/sync`, `/aliases`, `/signature`, `/signatures`, `/autoreply`, `/crypto` |
| Carpetas, contadores | `/accounts/{id}/folders`, `/folders/{id}`, `/unread`, `/unified/{role}/messages` |
| Leer | `/folders/{id}/messages`, `/folders/{id}/threads`, `/search`, `/messages/{id}`, y por mensaje: `/body`, `/attachments`, `/source`, `/opened`, `/thread`, `/phishing`, `/receipts`, `/language`, `/translation` |
| Organizar | `/messages/batch`, `/messages/{id}/flags`, `/move`, `/archive`, `/spam`, `/labels`, `/snooze`, `/unsubscribe`; `/labels`, `/virtual-folders`, `/rules`, `/notification-rules`, `/archive`, `/spam` |
| Escribir | `/messages/{id}/reply`, `/forward`, `/draft`; `/accounts/{id}/send`, `/drafts`, `/scheduled`, `/senders`, `/check-message`; `/mailto`, `/templates`, `/text-blocks`, `/spelling`, `/follow-ups` |
| Cifrado | `/crypto/keys` |
| Calendario | `/calendars`, `/calendars/{id}/ics`, `/agenda`, `/events`, `/events/{id}/meeting`, `/messages/{id}/invitation`, `/dav-accounts`, `/sync-conflicts` |
| Tareas, notas, contactos | `/tasks`, `/notes`, `/note-groups`, `/task-lists`, `/address-books`, `/address-books/{id}/vcf`, `/contacts`, `/contacts/{id}/photo`, `/contacts/duplicates`, `/contacts/merge`, `/contact-categories`, `/contact-groups` |
| Noticias | `/feeds`, `/feed-items` |
| Claves de traducción | `/translation`, `/translation/keys` |
| Adjuntos en S3 | `/storage`, `/shared-files` |
| Sincronizar dispositivos | `/device-sync` |
| Importar y exportar correo | `/import`, `/export` |
| Webhooks | `/webhooks` |

Solo en la aplicación, porque necesitan su ventana: imprimir y guardar en PDF, mostrar las notificaciones y
elegir Rustlook como programa de correo por defecto.

Por seguridad, algunas cosas solo se pueden hacer en el propio ordenador: crear tokens, cambiar los
ajustes `api`, elegir el programa que convierte ficheros PST (`import.readpst`) o la carpeta de las
copias de seguridad (`backup.folder`), restaurar una copia y configurar la sincronización entre
dispositivos (`device_sync`, y su código).

## Ejemplos

Con `API=http://127.0.0.1:8765`.

Últimos mensajes sin leer, de todas las cuentas:

```sh
curl "$API/v1/unified/inbox/messages?limit=20" | jq '.[] | select(.flags.seen | not) | .subject'
```

Enviar un mensaje:

```sh
curl "$API/v1/accounts/1/send" -H 'Content-Type: application/json' -d '{
  "to": [{"name": "Ana", "email": "ana@example.com"}],
  "subject": "Hola", "body_text": "Enviado con la API"}'
```

Responder al mensaje 42. `reply` prepara los destinatarios, el asunto y el texto citado; tú añades
el tuyo y lo envías:

```sh
curl "$API/v1/messages/42/reply" \
  | jq '.message | .body_text = "De acuerdo, gracias.\n" + .body_text' \
  | curl "$API/v1/accounts/1/send" -H 'Content-Type: application/json' -d @-
```

Con `reply?html=true` (y `forward?html=true`) viene también un `body_html` que conserva el formato
del original. Añade tu texto también ahí, justo después de `<body>`.

Archivar varios mensajes a la vez:

```sh
curl "$API/v1/messages/batch" -H 'Content-Type: application/json' \
  -d '{"action": "archive", "ids": [42, 43, 44]}'
```

Cambiar un ajuste (solo cambia lo que envías; `null` recupera el valor de serie):

```sh
curl -X PATCH "$API/v1/settings" -H 'Content-Type: application/json' \
  -d '{"mail": {"sync_minutes": 10}}'
```

Añadir una cuenta de Google. Abre la `url` de la respuesta en un navegador del mismo ordenador y
vuelve a preguntar hasta que `status` sea `done`:

```sh
curl "$API/v1/oauth/sign-in" -H 'Content-Type: application/json' \
  -d '{"provider": "google", "email": "tu@gmail.com"}'
curl "$API/v1/oauth/sign-in"
```

## Webhooks

En vez de preguntar a la API una y otra vez, Rustlook puede avisarte: cuando pasa algo envía un `POST`
con un JSON a las direcciones que elijas, en segundo plano. Se configuran en *Preferencias > API REST >
Webhooks* o con `/webhooks`:

```sh
curl "$API/v1/webhooks" -H 'Content-Type: application/json' -d '{
  "url": "https://example.com/hook", "events": ["mail.received", "task.completed"],
  "accounts": {"mail": [1]}, "detail": "summary"}'
```

Lo que llega:

```json
{
  "type": "mail.received",
  "timestamp": "2027-01-14T09:00:00.000Z",
  "account": {"kind": "mail", "id": 1, "email": "ana@example.com"},
  "data": {"id": 42, "subject": "Hello", "from": {"name": "Bea", "email": "bea@example.org"}, "…": "…"}
}
```

`detail` decide cuánto se cuenta. Cada nivel se suma al anterior, y lo que no tiene valor no aparece:

| Evento | `minimal` (por defecto) | `summary` | `full` |
|---|---|---|---|
| `mail.received`, `mail.updated`, `mail.returned` | `id`, `folder_id`, `message_id`, `date`, `flags` | `subject`, `from`, `to`, `cc`, `attachments` | `text` |
| `mail.sent` | `message_id`, `date` | `subject`, `from`, `to`, `cc`, `attachments` | `text` |
| `mail.send_failed` |  | `subject`, `to`, `cc`, `error` |  |
| `mail.no_reply` | `message_id`, `sent_at`, `due_at` | `subject`, `to` |  |
| `event.created`, `.updated`, `.deleted`, `.reminder` | `id`, `calendar_id`, `uid` | `summary`, `start`, `end`, `all_day`, `location`, `rrule` | `description` |
| `task.created`, `.updated`, `.completed`, `.deleted`, `.due` | `id`, `calendar_id`, `uid` | `summary`, `due`, `all_day`, `priority`, `status`, `percent`, `completed` | `description` |
| `contact.created`, `.updated`, `.deleted` | `id`, `address_book_id`, `uid` | `full_name`, `emails`, `organization` | `phones`, `notes` |
| `news.received` | `id`, `feed_id`, `published` | `title`, `link`, `author`, `feed` | `content` |
| `account.added`, `account.removed` | `id` | `email`, `display_name` |  |
| `sync.failed`, `sync.recovered` |  | `error` |  |
| `app.started`, `app.stopped` | `version` |  |  |

- `mail.received` es correo nuevo en la bandeja de entrada, sin contar el no deseado, e incluye los
  mensajes que se devuelven a ella. `mail.updated` es un mensaje leído, destacado o respondido;
  `mail.returned`, uno que estaba pospuesto; `mail.no_reply`, un recordatorio de seguimiento. Las
  respuestas automáticas no causan `mail.sent`.
- `event.reminder` y `task.due` llegan a la hora del aviso. `event.reminder` necesita los avisos de
  eventos de Preferencias, y lleva también `start` en `minimal`; `task.due` lleva `due`.
- `sync.failed` llega cuando una cuenta deja de sincronizar, no en cada fallo.
- La primera sincronización de una cuenta y la primera consulta de una fuente no causan eventos, y
  borrar un calendario o una cuenta enteros tampoco causa uno por cada cosa que tenían.
- Con `accounts`, lo que solo está en este equipo, como el calendario local, no se envía. Sin él (o con
  `null`), se envía todo.

Siguen [Standard Webhooks](https://www.standardwebhooks.com), que tiene bibliotecas para comprobar la
firma (`webhook-signature`) con la clave que se devuelve al crearlos, también en Preferencias.
Cualquier respuesta 2xx vale. Si no, se reintenta tras 1, 5 y 30 minutos, 2 y 5 horas, y dos veces
tras 10 horas, y después se descarta; nada espera más de 3 días. Un evento puede llegar dos veces:
compara `webhook-id`. Responde 410 para desactivar el webhook. `/webhooks/{id}/test` envía una prueba.

Las direcciones deben ser `https://`; `http://` solo vale dentro de la red local. Los webhooks se
envían mientras Rustlook está abierto; el resto sale cuando se vuelve a abrir.
Al revocar un token se desactivan los webhooks creados o cambiados con él.

## Cambiar la API

El documento se escribe a mano, y las pruebas lo mantienen al día: fallan si una ruta, un código o un
campo está en el código y no en el documento, o si un ajuste o su valor de serie no coincide. Se
comprueban todas las peticiones que hacen las pruebas de `rustlook-api`, así que una ruta nueva
necesita una prueba que la use.
