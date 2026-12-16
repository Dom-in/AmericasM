# Resource caching

Players don't download a server's resources on every join. Both the game client and the server keep caches, so a join only fetches what is new or changed. This page explains what is kept where, when files are downloaded again, and how to clear a cache.

## Overview

1. A player joins a server.
2. The server sends the list of files each resource needs, with the BLAKE3 hash and size of every file. The list is signed, so the client can trust it.
3. The client looks up each hash in its own cache.
4. Files it already has are used straight from the cache.
5. Missing files are downloaded from the server's asset port (`/asset/<hash>`), checked against the hash, and stored.
6. The resources start and the player spawns.

Files are cached one by one and keyed by their content. Changing one script means downloading that one script again, not the whole resource.

## The client's caches

The client keeps everything in its multiplayer data folder (`data-mp`), never in the singleplayer `data` folder.

```text
data-mp/
├── resource-cache/          shared cache: models, textures, maps, audio
├── resource-cache-priv/     private cache: scripts and page files, scrambled
├── resource-cache.key       this install's key for the private cache
└── ...
```

| Folder | What is in it | Stored as |
| --- | --- | --- |
| `resource-cache` | Stream assets (vehicles, maps, clothing, textures, collisions) and page audio | Plain files, because the game and the sound player open them by path |
| `resource-cache-priv` | Client and shared scripts, `resource.toml`, page markup, styles, scripts and images | Scrambled with this install's key |

Both are shared by every server you join: a file two servers use is stored once. Each holds up to 4 GiB; the least recently used files go first when one is full. Files of resources that are running are never removed.

### The private cache

Client scripts and pages run on the player's machine, so they always reach it. The private cache keeps them from sitting on disk as readable files that anyone browsing the folder could open and copy.

- A key is made once per install (`resource-cache.key`) and never leaves the machine.
- Each file is stored as a short header (a marker and the file's hash), then its bytes XORed with a BLAKE3 keystream made from the key and that hash.
- The client unscrambles a file in memory when a resource loads it, and checks its hash every time.
- Without the key the files can't be read. Another install's key doesn't open them either: such files count as damaged and are downloaded again.

This keeps casual copying out. It is not protection against someone who controls the PC, because the key sits next to the cache. Server owners should still keep anything secret in server scripts, which never leave the server.

Caches from older versions keep working. A script found plain in `resource-cache` is moved into `resource-cache-priv`, scrambled, on the next join, and the plain copy is deleted. Nothing is downloaded again for that.

## The server's file cache

The server indexes every file of a resource when it starts and on `refresh`, `ensure` and `restart`, and needs each file's hash for the list it sends to players. It keeps those hashes in its own cache next to the resources folder:

```text
<server>/
├── cache/
│   └── files/
│       └── hashes.tsv
├── resources/
└── server.cfg
```

`hashes.tsv` holds the hash, size and modification time of each file. On the next start a file whose size and modification time are unchanged keeps its hash, so the server doesn't read big stream assets again before players can join. Any other file is hashed again and the cache is updated.

- Files changed in the last two seconds are not cached, so a quick second edit can never keep an old hash.
- The asset port hashes the bytes it sends, and the client checks every file it receives, so even a wrong entry can't hand out wrong content.
- The server manages this cache itself. Deleting `cache/files` is safe: the next start hashes everything once and writes it again.

The server cache and the players' caches are separate. Restarting or clearing one doesn't touch the other.

## When a file is downloaded again

| What happened | What the client does |
| --- | --- |
| Nothing changed | Uses the cached file |
| The file was edited | Downloads the new version (its hash changed) |
| A file was added | Downloads it |
| A file was removed | Stops using it; it ages out of the cache |
| The resource was renamed or moved | Uses the cached files if their content is the same |
| The player cleared their cache | Downloads everything once |
| The player's cache was full | Downloads the files that were removed to make room |

Restarting the server doesn't make players download anything again. Only changed files are fetched.

## Preparing files before players join

The server hashes and indexes every resource when it starts and when you `ensure` or `restart` one, before players get the new file list. With the file cache this is quick for files that didn't change. After updating a big resource, `ensure` or `restart` it once before announcing the update, so the first players don't wait for its files to be indexed.

## Serving downloads through a caching proxy

Asset answers are made to be cached:

- Each file is served at `/asset/<blake3>`, so a URL always means the same bytes.
- Answers carry `Cache-Control: public, max-age=31536000, immutable`, an `ETag` and `X-Content-BLAKE3`.
- Range requests are supported, so large downloads can resume.

The client fetches from the server's own address, on the asset port the server announces (`asset_http_bind`, by default the game port + 2). A caching reverse proxy therefore has to answer on that address and port, for example nginx on the same host in front of an `asset_http_bind` moved to `127.0.0.1`. Cache `/asset/` for as long as you like and keep every other path uncached. A separate CDN domain isn't used by the game client for `/asset/` today.

`asset_cdn_url` only redirects the older `/resources/<name>/stream/<file>` route to a CDN, with the hash in `X-Content-BLAKE3`.

## Tips for server owners

- Keep resources tidy and avoid duplicate copies of the same big files.
- Optimise large vehicle, map and clothing assets: smaller files download faster for everyone.
- Don't touch files you didn't change: an edit means a new download for every player.
- Test updates on a test server before putting them on your live one.
- There is no need to clear `cache/files` regularly.

## Questions

**Does clearing my cache improve FPS?**
No. It can fix a damaged download, but it isn't a performance tweak.

**How do I clear my cache?**
Close the game, then delete `resource-cache` and `resource-cache-priv` in `data-mp`. Keep `resource-cache.key`, or delete it too to start fresh. Everything is downloaded again on your next join.

**Does restarting the server clear players' caches?**
No. Players keep their files, and only changed ones are downloaded.

**Why did I download a resource again after an update?**
Its files changed, so their hashes changed.

**Can I read the scripts in my private cache?**
Not as files. The client unscrambles them in memory when it runs them.
