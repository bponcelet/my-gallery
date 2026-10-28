# Family library

Members of a household share their photos through one folder on a NAS or a
shared drive. Each member keeps their own library on their computer, with
their own settings: language, space for originals, analysis, and so on.

Decisions:

- Everything not hidden is shared.
- Any member can edit or delete a shared photo, for everyone.
- The names of people travel with the photos.

Code: `src-tauri/src/family/`. The exchange runs inside the sync, in
`sync::reconcile`.

## Why not one library on the NAS

SQLite is not safe over SMB/NFS: file locks are unreliable, and WAL mode needs
shared memory, which network drives lack. Two computers writing to one
database would eventually corrupt it. It would also stop working when the NAS
is off, and personal data (favorites, hidden items, faces) would have to be
shared or worked around.

So every computer keeps its own database. The family folder holds only plain
files. Each computer writes only its own member's files.

## The family folder

```text
<family folder>/
  .mygallery-family.json         family id and name
  .mygallery-target.json         storage location marker
  originals/ab/cd/<sha256>.<ext> everyone's originals, once
  thumbs-small/ thumbs-medium/ previews/   by SHA-256
  library-snapshots/<library>/   each member's database snapshots (no face data)
  members/<member>/profile.json  { member, name, joined_at }
  members/<member>/changes/000000001.json …
```

The folder is a storage location of kind `family` in every member's library.
That means backup, verification, offload and recall work as for any NAS
folder. Because originals are content-addressed, a photo two members both have
is stored once.

## Changes

A change file is immutable. It is written through a temporary file and a
rename, so readers never see half a file:

```json
{ "member": "3f9a…", "seq": 12, "stamp": "2026-10-28T09:14:03.120Z|3f9a…",
  "changes": [
    { "item": "album:7c1e…", "fields": { "name": "Annecy 2026" } },
    { "item": "<sha256>", "asset": { "original": "originals/…", "file_name": "IMG_2041.HEIC", … },
      "fields": { "date": "…", "location": [45.9, 6.1], "albums": ["7c1e…"] } },
    { "item": "<sha256>", "fields": { "title": "Lake", "deleted": true } }
  ] }
```

- **Items** are photos (identified by SHA-256) or `album:<uuid>`. Albums get a
  `uuid` the first time they are published.
- **`asset`** carries a photo's details when the photo is new to the family.
  The receiver inserts it as offloaded: its original stays in the family
  folder, and its thumbnails are copied locally so it can be browsed offline.
- **Fields:** `title`, `caption`, `date`, `location`, `keywords`, `rotation`,
  `albums`, `deleted` and `faces`. Albums have `name` and `deleted`.
- **Stamps:** `<UTC time>|<member>`, compared as strings. Each field is
  last-writer-wins, except `faces`, which is merged (see below).
- **Empty fields:** a new item publishes only its non-empty fields, and stores
  empty ones with an empty stamp. That way, when two members both had the same
  photo, an empty title never erases the other's title.

## Detecting edits without hooks

For each shared field, `family_state(item, field, value, stamp)` keeps the
value the library had at the last exchange.

- **Publishing:** a different value now is a local edit. It is published with
  a new stamp. This catches every way of editing (Info panel, Adjust Date,
  duplicate merge, …) without instrumenting commands.
- **Receiving:** a change applies when its stamp is newer than the stored one.
  The stored value then becomes what the library holds after applying it,
  which can differ, for example an album not known here. As a result, received
  changes are never published back.

**Order of a run:**

1. Publish edits.
2. Publish new items.
3. Receive.
4. Apply face names.
5. Empty the bin.

Edits made while offline are published before older remote changes are
applied, so they are not lost.

## What is shared and what stays personal

| Shared | Personal |
|---|---|
| Photos and videos, except hidden ones | Favorites, Hidden |
| Title, caption, date, place, keywords, rotation | Settings, including the space for originals |
| Albums: names and membership | Manual events, people groups, sharing suggestions |
| Deletions and restores | Face data: detection, embeddings, crops |
| Names of people (face positions only) | |

Hidden items are still backed up to the family folder, because it is the
member's backup, but they are not announced to the others.

## Face names

Each computer detects and groups faces itself; biometric data never leaves it.
A shared photo's `faces` field lists its named faces as `[x, y, width, height,
name]`. The receiver stores them in `family_face_names` (merged by overlap; a
new name for the same face replaces the old one). After each exchange, it
matches them to its own faces (overlap ≥ 0.4):

- **Unnamed person:** named, or merged into the local person with that name.
- **Face with no person:** named.
- **Person already named here:** kept. Local names always win.
- **Rejected face:** a "Not this person" choice is respected.

Removals are never propagated, and empty lists are never published, so lists
cannot bounce between members.

## Deleting

A deletion is a `deleted: true` field. Every member moves the item to Recently
Deleted, so it can be restored for everyone. Each computer purges according to
its own retention. The member who deleted an item removes its files from the
family folder once both of these are true:

- the item was purged from that member's library;
- the deletion is older than 30 days (`BIN_DAYS`).

If the item was restored after its files were removed, its copy record is
dropped, so the next backup uploads it again from a member who still has the
original.

## Space on each computer

`Settings.local_originals_gb` (per computer, 0 = no limit) limits the space
used by originals. Beyond the limit, the sync marks the oldest originals that
have a verified copy for offload, favorites last
(`sync::offload_beyond`). Fetched originals are kept in `cache/`, up to 2 GB,
least recently used first out (`sync::trim_cache`).

Personal storage locations back up only the member's own items. The family
folder holds everyone's. Offloaded originals are backed up from another
reachable location.

## Joining and leaving

- **Join** (Settings › Family): choose the folder and enter your name. If the
  folder has no family yet, one is set up with the family name given.
  Otherwise the member joins it. Access is controlled by the NAS folder
  permissions; there are no accounts.
- **Leave:** the other members' items are removed from this library (they stay
  in the family folder). Your own items stay. The folder remains a storage
  location, because it may hold your offloaded originals.

## Limits and possible next steps

- **Conflicts** are resolved by the computers' clocks: a clock far ahead
  always wins.
- **Change files** accumulate, about 500 changes per file. A member could
  later write a compacted snapshot.
- **Shared thumbnails** keep the rotation they had when the photo was first
  shared. Receivers rotate their own copies.
- **Exchanges** run every 10 minutes, at startup, and on "Exchange Now". Edits
  do not wake the sync yet.
- **Always-on home server** (later): a mode of the app that keeps the family
  folder's analysis up to date for everyone.
