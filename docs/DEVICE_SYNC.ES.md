# Sincronización entre dispositivos

*[English](DEVICE_SYNC.md)*

Rustlook no tiene servidor, así que los dispositivos dejan ficheros cifrados en un sitio que el
usuario ya tiene y mezclan lo que encuentran allí.

## Ficheros

- Cada dispositivo escribe solo sus ficheros, uno por grupo (`settings`, `mail`, `calendar`,
  `contacts`, `photos`, `notes`, `news`, `junk`), con **todo lo que sabe**, no solo sus cambios. Nadie pisa a nadie y no
  hacen falta bloqueos. Un dispositivo que desaparece no se lleva nada que los demás no tengan.
- Nombre: `<grupo>.<dispositivo>.<parte>.rlsync`. `<grupo>` sale del código y `<dispositivo>` es
  aleatorio.
- Contenido: un número de formato y JSON, comprimidos y sellados con AES-256-GCM. El nombre forma
  parte del sello: un fichero no se puede hacer pasar por otro.
- El sitio ve cuántos ficheros hay, su tamaño y cuándo cambian. Nada más.

| Sitio | Cómo |
|---|---|
| Correo | Carpeta `Rustlook-Sync` de una cuenta, un mensaje por fichero. Rustlook no la muestra. En Gmail, los ficheros sustituidos van a la papelera y los actuales se ven en Todos. |
| Carpeta | Cualquiera que otro programa copie entre los dispositivos. |
| S3 | `devices/` dentro de la carpeta de Preferencias > Almacenamiento. |

## Código

128 bits aleatorios y 32 para notar erratas, en 32 letras y cifras. De él salen todas las claves. Se
guarda en el llavero. Solo se puede recuperar desde otro dispositivo; sin él no se pierde nada, porque
cada dispositivo tiene todos sus datos.

## Mezcla

- Cada elemento tiene una clave igual en todos los dispositivos y, en cada campo, la hora de su último
  cambio. Gana el más reciente, campo a campo.
- Cada elemento recuerda además qué cambios de cada dispositivo ha visto. Así se distingue un cambio
  hecho tras leer otro de dos hechos a la vez. Del texto de una plantilla, un bloque o
  una nota, la versión que pierde se guarda aparte.
- Un borrado solo vale si quien borró conocía todos los cambios; si no, gana el cambio. Tampoco se
  borra un calendario o una libreta con algo nuevo dentro.
- Lo que un dispositivo tenía al unirse pierde frente a lo de los demás, y se añade si no lo tienen.
- Lo que aún no se puede colocar (una regla de una cuenta que no está aquí) espera. Quitar una cuenta
  de un dispositivo no borra nada en los demás.
- El texto y su formato ganan o pierden juntos.
- Los grupos se mezclan miembro a miembro. Si el contacto de un miembro no está en este dispositivo,
  queda su dirección.
- Una regla de avisos de un calendario que se sincroniza con un servidor se queda en su dispositivo.
- Los tipos y campos de versiones más nuevas se conservan y se pasan a los demás.
- Los borrados se recuerdan 400 días.

## Copias de seguridad

Restaurar una apaga la sincronización en ese ordenador: los demás traerían de vuelta cada cambio y
borrado posterior. Al unirse otra vez con el código, lo que se había borrado vuelve en todos; en lo que
existe en los dos lados, ganan los demás. Para que gane lo restaurado, empieza de nuevo con otro código.

## Cuándo

A los cinco segundos de arrancar, antes de un minuto tras cada cambio hecho aquí, y cada cinco minutos
(se puede cambiar) para buscar los de los demás.

## Añadir algo que sincronizar

Añade un `Kind` a `KINDS` en `crates/rustlook-store/src/device_sync.rs`. Si una migración añade una
columna a una tabla sincronizada, la prueba `no_column_is_forgotten` falla hasta que se decida si
viaja. Los ajustes nuevos viajan solos; los propios de cada dispositivo van en `OWN`, en
`crates/rustlook-core/src/device_sync.rs`.

Deja fuera lo que enviaría cada dispositivo (correos programados, respuestas automáticas, webhooks) y cualquier
secreto.
