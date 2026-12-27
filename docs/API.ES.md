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
# {"status":"ok","version":"0.4.0"}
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
| 502 | Ha fallado el servidor de correo, de calendario o de almacenamiento |

- Las listas de mensajes admiten `limit` (hasta 500) y, por carpeta, `offset`.

## Qué cubre

| Área | Rutas (bajo `/v1`) |
|---|---|
| Ajustes, tokens, copias de seguridad | `/settings`, `/tokens`, `/backups` |
| Cuentas | `/accounts`, `/oauth/sign-in`, y por cuenta: `/sync`, `/aliases`, `/signature`, `/autoreply`, `/crypto` |
| Carpetas, contadores | `/accounts/{id}/folders`, `/folders/{id}`, `/unread`, `/unified/{role}/messages` |
| Leer | `/folders/{id}/messages`, `/folders/{id}/threads`, `/search`, `/messages/{id}`, y por mensaje: `/body`, `/attachments`, `/source`, `/opened`, `/thread`, `/phishing`, `/receipts` |
| Organizar | `/messages/batch`, `/messages/{id}/flags`, `/move`, `/archive`, `/spam`, `/labels`, `/snooze`, `/unsubscribe`; `/labels`, `/virtual-folders`, `/rules`, `/notification-rules`, `/archive`, `/spam` |
| Escribir | `/messages/{id}/reply`, `/forward`, `/draft`; `/accounts/{id}/send`, `/drafts`, `/scheduled`, `/senders`, `/check-message`; `/mailto`, `/templates`, `/spelling`, `/follow-ups` |
| Cifrado | `/crypto/keys` |
| Calendario | `/calendars`, `/calendars/{id}/ics`, `/agenda`, `/events`, `/events/{id}/meeting`, `/messages/{id}/invitation`, `/dav-accounts`, `/sync-conflicts` |
| Tareas, notas, contactos | `/tasks`, `/notes`, `/note-groups`, `/task-lists`, `/address-books`, `/address-books/{id}/vcf`, `/contacts`, `/contacts/{id}/photo`, `/contacts/duplicates`, `/contacts/merge`, `/contact-categories`, `/contact-groups` |
| Noticias | `/feeds`, `/feed-items` |
| Adjuntos en S3 | `/storage`, `/shared-files` |
| Importar y exportar correo | `/import`, `/export` |

Solo en la aplicación, porque necesitan su ventana: imprimir y guardar en PDF, mostrar las notificaciones y
elegir Rustlook como programa de correo por defecto.

Por seguridad, algunas cosas solo se pueden hacer en el propio ordenador: crear tokens, cambiar los
ajustes `api`, elegir el programa que convierte ficheros PST (`import.readpst`) o la carpeta de las
copias de seguridad (`backup.folder`), y restaurar una copia.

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

## Cambiar la API

El documento se escribe a mano, y las pruebas lo mantienen al día: fallan si una ruta, un código o un
campo está en el código y no en el documento, o si un ajuste o su valor de serie no coincide. Se
comprueban todas las peticiones que hacen las pruebas de `rustlook-api`, así que una ruta nueva
necesita una prueba que la use.
