# Sync between devices

*[Castellano](DEVICE_SYNC.ES.md)*

Rustlook has no server, so the devices leave encrypted files in a place that the user already has
and merge what they find there.

## Files

- Each device writes only its own files, one per group (`settings`, `mail`, `calendar`, `contacts`,
  `news`, `junk`), with **everything it knows**, not only its own changes. Nobody overwrites anybody
  and no locks are needed. A device that is gone leaves nothing behind that the others lack.
- Name: `<group>.<device>.<part>.rlsync`. `<group>` comes from the code and `<device>` is random.
- Content: a format number and JSON, compressed and sealed with AES-256-GCM. The name is part of the
  seal, so one file cannot be passed off as another.
- The place sees the number of files, their size and when they change. Nothing else.

| Place | How |
|---|---|
| Mail | Folder `Rustlook-Sync` of an account, a message per file. Rustlook does not show it. In Gmail, replaced files go to the Trash, and the current ones can be seen in All Mail. |
| Folder | Any folder that another program copies between the devices. |
| S3 | `devices/` inside the folder of Preferences > Storage. |

## Code

128 random bits and 32 to notice typing errors, in 32 letters and digits. All the keys come from it.
It is kept in the keyring. There is no way to recover it other than another device; nothing is lost
without it, because each device has all its data.

## Merging

- Every item has a key that is the same on all devices, and each of its fields, the time of its last
  change. The newest one wins, field by field.
- Each item also remembers which changes of each device it has seen. That tells a change made after
  reading another from two made at once. Of a template's text, the version that loses is kept as
  another template.
- Deleting only holds if the device that deleted knew about every change: otherwise, the change wins.
  A calendar or address book with something new inside is not deleted either.
- What a device had when it joins loses to what the others have, and is added if they do not have it.
- What cannot be placed yet (a rule for an account that is not on this device) waits. Removing an
  account from one device deletes nothing on the others.
- Kinds and fields of newer versions are kept and passed on.
- Deletions are remembered for 400 days.

## When

Five seconds after starting, within a minute of each change made here, and every five minutes
(it can be changed) to look for changes from the others.

## Adding something to sync

Add a `Kind` to `KINDS` in `crates/rustlook-store/src/device_sync.rs`. If a migration adds a column to
a synced table, the test `no_column_is_forgotten` fails until it is decided whether it travels. New
settings travel by themselves; those that belong to each device go in `OWN`, in
`crates/rustlook-core/src/device_sync.rs`.

Leave out whatever every device would send (scheduled messages, automatic replies) and any secret.
