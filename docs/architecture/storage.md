# Storage and cache

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Artifact format | `distribution.md` §6 |
| Queries that read the Artifact | `run.md` |

## 1. Summary

S3 is the storage backend of pnex-atlas. The Bucket keeps the sources, the Places tables and the Artifacts. `geo run` reads the Artifact from S3 and does not need a local copy. A sparse local file keeps the Artifact blocks that the queries read, and a thread copies the rest in the background. The operator selects a Cache profile: less disk and slower, or more disk and memory and faster.

## 2. Concepts

- **Object store**: the access layer to S3, from the `object_store` crate. It also reads `file://` paths, for tests and for an Artifact from a torrent.
- **Block**: a part of 128 KiB of the Artifact, at an aligned offset. The Cache keeps Blocks, not files.
- **Block key**: Artifact sha256 + Block number. A new Artifact gives new keys, so old Blocks never serve a new Artifact.
- **Range read**: one S3 `GET` with a `Range` header. It reads one Block or more.
- **Sparse file**: a local file with the size of the remote file. It uses disk space only for the Blocks that it has.
- **Pinned part**: an Artifact part that the server reads at start and keeps in the Cache. With a limit of the Cache, there are none.
- **Channel**: a small JSON object in the Bucket (`channels/<name>.json`) that gives the key of one Artifact. `PNEX_ATLAS_ARTIFACT` can give a Channel instead of an Artifact.
- **Swap**: the change from one Artifact to the next in a Run, without a restart.
- **Cache profile**: the location and the limit of the Cache. See §3.1.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    query[Query] --> dir[Artifact reader]
    dir --> cache[Cache folder]
    cache -- miss --> store[Object store]
    store --> s3[(S3 Bucket)]
    store --> file[(Local file)]
```

## 3. Operation

### 3.1 Cache profiles

The operator selects a profile with two choices: where the Cache folder is, and the limit `PNEX_ATLAS_CACHE_SIZE` (D108). The code is the same for all of them.

| Profile | Cache folder | `PNEX_ATLAS_CACHE_SIZE` | Speed |
|---|---|---|---|
| `s3` | in memory (`tmpfs`) | necessary | limited by the network |
| `small` | on a disk that is smaller than the Artifact | necessary | limited by the network for a Block that is not in the Cache |
| `disk` | on a disk with space for all | empty | limited by the disk, then by the memory |
| `memory` | on a disk with space for all | empty | the page cache keeps all the files, if the machine has the memory |

After a start and after a Swap, the server reads the hot files one time in the background (D112). These are the Pinned parts, the Rescue Index and the areas: 39 GB for the world. It does this only if they fit in 3/4 of the memory, or of the memory limit of the container. The Cache limit must also be two times their size. For fast searches of the world, use 64 GB of memory and `PNEX_ATLAS_CACHE_SIZE=76GiB` on a disk of 105 GB. For the fastest ones, put all the files on a local NVMe disk, with no limit (`deployment.md` §3.5).

Measures of France, with 4 clients and an S3 in the same region (journal `2026-12-24-cache-profiles.md`):

| Profile | Disk | Memory | Search, first time (median, p95) | Search, second time (median, p95) |
|---|---|---|---|---|
| `disk` | 13 GB | 2.5 GB | 56 ms, 1.3 s | 6 ms, 40 ms |
| `small`, 3 GiB | 5.8 GB | 2.1 GB | 155 ms, 3.2 s | 103 ms, 1.1 s |
| `s3`, 3 GiB | 0 | 6 GB | 96 ms, 1.1 s | 103 ms, 0.7 s |

The limit is for the files of the Index and for the Tiles of the Router together (`routing.md` §3.4). The Cache folder also needs space for the libpostal model, the Rescue Index and the areas: 3 GB for France, 20 GB for the world. `deployment.md` §3.4 gives the smallest system. If the hot files do not fit, the areas of the world are also below the limit (D115). Then the other files of the world need about 12 GB.

```mermaid
---
config:
  layout: elk
---
flowchart TD
    miss[A query needs a missing Block] --> space{Space below the limit?}
    space -- yes --> copy[Copy the Block from S3]
    space -- no --> old[Look at the oldest Block]
    old --> used{In use, or read since the last look?}
    used -- yes --> old
    used -- no --> hole[Remove it from the file]
    hole --> space
```

- A query pins its Blocks until it does not need their bytes. The server never removes a pinned Block: the hole in the file gives zeros, and the response is then incorrect with no error.
- If the hot files do not fit, an open Index keeps no Block (D115). The readers of the dictionaries, the columns and the field lengths read a part of the file just before they use it. Each thread keeps its last 16 parts, about 2 MB.
- A search can read a column in the order of the documents. Then it reads the next Blocks before it needs them, 4 MB at most for each read.
- If the queries in progress use all the Cache, a new read waits 3 s for space. Then it fails and its request gives `503`. Set a larger limit.
- With a limit, no thread copies the rest of the Index, and the Pinned parts are not special.
- At a normal stop, the server writes the list of its Blocks (`.map` files). The next start continues with them. After a crash, it starts with an empty Cache.
- With a limit, the server does not check the `sha256` of the Index: it never has all the bytes. `geo publish` checks them before the upload.

### 3.2 Read of a Block

```mermaid
sequenceDiagram
    participant Q as Query
    participant L as Sparse file
    participant S as S3
    participant F as Background copy
    Q->>L: read a range
    alt all the Blocks are in the file
        L-->>Q: mmap of the range
    else some Blocks are missing
        L->>S: parallel Range reads
        S-->>L: bytes
        L-->>Q: mmap of the range
    end
    F->>S: Range reads of the other Blocks
    S-->>L: bytes
```

- tantivy reads full arrays in one piece. The `mmap` gives them with no copy, and the OS page cache keeps them in memory.
- The `mmap` of the files is for random reads (`MADV_RANDOM`), except the `fast` and `fieldnorm` files. Otherwise, the system reads up to 8 MB around each small read.
- The Artifacts of one Bucket or of one server use the same client. Thus the server makes the DNS request and the TLS connection one time.
- The server is ready when the Pinned parts are in the local file. Then a thread copies the rest of the Index.
- When two queries need the same missing Block, the server makes only one Range read.
- A Range read has 64 Blocks maximum (8 MiB). The server makes 16 of these large reads at the same time maximum, or 128 small ones.
- The local folder has the `sha256` of the Artifact as its name. At start, the server deletes the folders of the other Artifacts that no process uses.
- A file with all its Blocks and the correct `sha256` gets a `.done` file next to it. After a restart, the server reads this file from the local disk only. During the copy, an `.at` file gives the position every 256 MiB. After a stop, the next process continues from there.
- Only one process can use a local folder. A second process stops at start with an error.
- If a Range read fails after its retries, the request gives HTTP `503`. The other reads of this request fail immediately.

### 3.3 Change of dataset version

In Pelias, a new dataset needs a new Elasticsearch index, then a change of the index aliases. In pnex-atlas, a new dataset is a new Artifact key. Two ways change the version, and neither needs an alias:

| Way | What the operator changes | Effect |
|---|---|---|
| Rolling update | `PNEX_ATLAS_ARTIFACT` (key or prefix of the new Week) in the Kubernetes `ConfigMap` or the env file | new pods start with the new Artifact, then the old pods stop (`deployment.md` §3.2) |
| Channel | the content of `channels/<name>.json` in the Bucket | each Run reads the Channel at an interval and does a Swap |

```mermaid
sequenceDiagram
    participant O as Operator
    participant B as Bucket
    participant R as Run
    O->>B: write channels/prod.json (new key)
    R->>B: read channels/prod.json (each PNEX_ATLAS_ARTIFACT_POLL)
    B-->>R: new key
    R->>B: read new Manifest, check format version
    R->>R: copy the full Index, load the Components
    R->>R: Swap: new requests use the new Artifact
    R->>R: old requests finish, then delete old Blocks
```

- A Channel contains the key of the Artifact, from the folder that contains `channels/`: `{"artifact": "artifacts/geo-2026-W49.tar"}`.
- A Channel can have a `date` (`2026-12-21T13:51:30Z`). If the date is before the last one, the server ignores the Channel. GitHub can give the old file again for a minute after a change. A rollback needs a new date.
- During the load, the old Artifact serves all the requests. The Swap waits for the full copy of the new Index, so the first requests on it are not slow. Thus the local disk must have space for two Artifacts.
- With `PNEX_ATLAS_CACHE_SIZE`, the disk needs this limit and two times the files with no limit. For the world with a limit of 45 GB, this is 69 GB. If a pod uses more than its volume, Kubernetes stops it.
- For an update with no Swap, put the new Channels in another folder of the Bucket, next to the first one. Then change `PNEX_ATLAS_CHANNELS` with a rolling update. The old pods keep their Week until they stop.
- **Caution:** with one pod, do not put the new Channels in another folder. The new pod copies its files before it is ready, and no Service answers. On a shared disk with `PNEX_ATLAS_COPY_SPEED=5MB`, this was 51 minutes for the world. Change the Channels in the same folder: the Swap has no stop.
- The server deletes the local folder of the old Artifact at the next read of the Channel.
- The Swap keeps the libpostal model of the start.
- The Swap is atomic for each request. One response always comes from one Artifact.
- If the new Artifact fails (format version, sha256, Component error), the Run keeps the old Artifact and logs the error. It tries again later (D83). `/health/ready` stays `200`.
- If one location is absent, the server serves the others (D140). The metric `geo_artifacts_absent` gives their number for each Service. `/health/ready` of the Geocoder gives it in `absent_artifacts`, and stays `200`.
- Rollback: write the old key in the Channel, or set the old `PNEX_ATLAS_ARTIFACT`. The old Artifact is still in the Bucket (D16).
- Promotion: the operator copies `channels/staging.json` to `channels/prod.json` after a check.
- During a Swap, the memory holds the Pinned parts of two Artifacts. If the memory is too small for two, set `PNEX_ATLAS_ARTIFACT_POLL=0` and use the rolling update.
- Each response gives the Artifact version in the header `X-Geo-Artifact`.

### 3.4 Several regions

`PNEX_ATLAS_ARTIFACT` can give several URLs, with a space between them (D95). The Geocoder then answers as if one Artifact had all these regions.

- The Partitions of all the Artifacts go in one list. The score uses the statistics of all of them, so the order of the results does not depend on the number of Artifacts.
- The server puts together the Admin areas, the names and the Placeholder data at the load. If two Artifacts have the same area, for example the continent, the first one gives it.
- Two regions can have the same Place near their border. The server keeps one copy, the one with a country.
- A name can replace a URL (D102): `fr be lu`. It gives the public file of the region (`distribution.md` §3.4). A country in the region of its neighbours gives that region: `qa` gives `gcc`. `us` gives all the states, and `world` gives all the regions. For the Router, several names give Zones (`routing.md` §3.2).
- An Artifact of `geo csv` has the Places of the operator and no Admin areas (`ingestion.md` D181).
- Each URL can be a Channel. If one Channel changes, the server copies this Artifact only, then does one Swap.
- The Router puts Zones together in another way (`routing.md` §3.2).

### 3.4 Write

The `geo` build commands write to the Bucket with multipart uploads. An object key contains its version and never changes after the write (`distribution.md` D16). Thus no Cache entry can become wrong.

## 4. Requirements

1. `geo run` must read an Artifact from `s3://` and from `file://` with the same code.
2. The server must log the limit of the Cache at start.
3. The server must never log the S3 credentials, the values of the credentials file or the password of a URL.
4. The server must check the `sha256` of each entry before a Swap, and before it keeps a file for the next start. With a limit of the Cache, `geo publish` does this check.
5. If `PNEX_ATLAS_CACHE_SIZE` is not a size, the server must stop at start with an error.
6. A failed Range read must have retries with backoff. After the last retry, the query must give HTTP `503`, not a wrong result.
7. The server must expose the Cache metrics: Range reads, bytes from S3, used size and limit.
8. The Blocks of the Index and of the Tiles must not use more than `PNEX_ATLAS_CACHE_SIZE`. A removed Block must never give incorrect bytes to a query.
9. `geo run` must write to the local disk only in `PNEX_ATLAS_CACHE_DIR`. The logs go to stdout only.
10. When the Artifact changes, the server must delete the Blocks and the `disk` mode copy of the old Artifact.
11. A Swap must not give errors or mixed responses. A failed Swap must keep the old Artifact in service.
12. Each response must give the Artifact version in the header `X-Geo-Artifact`.

## 5. Decisions

- **D10 S3 is the storage backend.** The Bucket keeps all the data, and the server reads the Artifact through `object_store`. Any S3-compatible service works.
- **D11 Sparse local file with `mmap`.** The server copies the missing Blocks into a sparse file, then it reads the file with `mmap`. A thread copies the rest. This replaces `foyer`: a search on France asks for 237 MiB on average, and a Block Cache copies these bytes for each query.
- **D12 Cache mode from the env vars.** D108 replaced it.
- **D13 Pinned parts.** The server loads the hot Index parts at start (term dictionaries, fast fields, `fieldnorm` arrays, admin polygons). Thus a cold start does not give slow queries on these parts. The load is a copy of bytes, never a parse (`run.md` D38).
- **D14 Garage for local S3.** The dev compose uses Garage (S3-compatible, Rust, AGPL-3.0) as the local Bucket.
- **D95 Several Artifacts in one Geocoder.** The operator selects the regions, and each region has its own Build. The server reads all their Partitions and puts the small Components together at the load.
- **D46 Version change by key, no alias.** A dataset version is an Artifact key. A rolling update with a new `PNEX_ATLAS_ARTIFACT`, or a Channel with a Swap in the Run, changes the version. Rollback is the old key.
- **D108 Cache profiles.** The operator selects less disk and slower searches, or more disk and memory and faster ones. One limit, `PNEX_ATLAS_CACHE_SIZE`, and the location of the Cache folder give all the profiles. The server removes the oldest Blocks that no query uses.
- **D112 Hot files in memory.** The server reads the files that each search uses before the users need them. Without this, a network disk needs many minutes of random reads to give the full speed.
- **D115 Dictionaries and columns by small parts.** The hot files can be too large for the memory or the Cache. Then the server reads the files of `tantivy` only where a query needs them. Without this, the open files of the world used all of a small Cache for ever. The patched crates call `crates/touch`. SQLite reads the ready file of the areas in the same way (`crates/server/src/vfs.rs`). The Rescue Index and the libpostal model are still full copies. The format of the files does not change.
- **D119 One floor for a search.** The threads of a search share the best scores that they found in all the Partitions. A thread then does not read the blocks that cannot have a better score. The results stay the same.
- **D118 Likely regions for the typos.** With a small memory, a search for typos reads the Rescue Indexes of some regions only. These are the eight regions that know the rarest words of the text. It also reads the regions near the first three Places, the focus or a city of the text. `cities.tsv` has the large cities of the world, thus a city name with a typo also gives its region. With a large memory, the search reads all the regions.
- **D117 Time limit of the reads.** The reads of a request fail 30 s after its start, and the request gets `503`. Else a request with no client keeps its slot. A read that started before this time can continue, so the client gets its `503` after 32 s in all cases.
- **D129 The searches do not wait for the routes.** The Tiles of the Router and the Blocks of the Index have two lists of reads, and two limits for the writes of D114. With one list and one limit, the small reads and writes of the searches waited for a first long route. Each list uses at most 1/8 of the memory, and each limit too.
- **D131 Shared files on the disk before the ready state.** Each search reads the field lengths, the areas, the columns and the term dictionaries at random positions. With an empty Cache, a new word waited for hundreds of these reads. Thus the server first copies these files from the Object store: 29 GB for the world. It copies only the kinds that fit in 3/4 of the Cache limit. After 4 minutes, the server is ready, and it copies the rest in the background, with one read at a time.
- **D132 Speed limit of the copies of the start.** A new server can write 30 GB at the full speed of the network. If other applications use the same disk, this can stop them. `PNEX_ATLAS_COPY_SPEED` gives the largest number of bytes for one second. All the copies of the start and the background share it. The reads of the requests do not have this limit.
- **D152 The copies leave time on a slow disk.** Some SSDs become slower than `PNEX_ATLAS_COPY_SPEED` after many writes. With this variable, the server writes the search files by parts of 4 MB, not by parts of 64 MB. After each part, the copies wait for 3 times the duration of the write. Without this rule, the database of a Kubernetes node on the same disk waited, and the node stopped its operation.
- **D133 Fewer and larger reads of the disk.** A cloud disk has a limit on the number of reads, for example 5000 for one second. A new search did 4 KB reads, one after the other, and 24 new searches needed 80,000 reads. Now the server asks the disk for parts of 32 KB to 128 KB before their use. With a memory of 1 GB or more, it also keeps small parts of the Rescue Indexes in memory. These are the word filters and a summary of the dictionaries, about 80 MB for the world. The format of the files does not change.
- **D139 Reads at the same time.** One read of the Object store takes 30 ms to 100 ms. A new search did hundreds of them, and 70 % of its time was the wait for one read. Now the server does these reads together. They are the word statistics of all the regions, the names of the areas, and the positions of the near Places. It also searches around all the communes with one name together. "Santiago stadium" took 16 s with an empty Cache, because hundreds of areas have this name. The results stay the same.
- **D175 Credentials of each source.** One JSON file gives the headers of each `https://` host and the keys of each Bucket. It is a file, not a variable for each source, because a `Secret` of Kubernetes is a file. If a host sends the read to another host, this one does not get the headers. An error never contains a value of the file.
- **D174 The Index of a local Artifact has no copy.** If the Artifact is one `file://` file, the server reads the Index in this file. The disk had it two times: about 110 GB for the world, by calculation (133 GB of files, less 20 GB of other parts). The other parts need their own files, thus the server copies them. An Artifact in parts (`#part=`) is copied in full. **Caution:** do not write in the file while the server uses it, or the server can stop. Put a new Week in a new file. The server does not check the `sha256` of the Index in place: check the file after the download.
- **D143 Direct address of a public file.** GitHub sends each read of a release to another server. It refuses a client (`403`) that asks for this address too many times, and a search then gets `503`. The server keeps the address for 5 minutes, and the next reads go directly to it. A refused address gives a new request for the address. This rule is only for the reads of an Artifact: a Channel can change.
- **D140 An absent Artifact does not stop the others.** If a Channel or an Artifact does not open, the server writes the error in its log. It does the same if the data of a region has an error. It serves the other Artifacts, and it tries again at each `PNEX_ATLAS_ARTIFACT_POLL`. If this location had an Artifact in service, this Artifact stays. The process stops only if all the Artifacts are absent, or if there is no poll.
- **D192 A start with no network.** If the network or GitHub does not answer, the server starts with the files of its Cache. For this, the Cache keeps the last Channel, the Manifest, and the small entries and lists that each start reads. The server uses them only after the tries on the network fail. The next poll reads the Channel again. An Artifact that the server answers "not found" for is absent, as before. The Cache must have all the files: with `PNEX_ATLAS_CACHE_SIZE`, a search that needs an absent Block gets `503`. The Cache also keeps the start of each PMTiles file, and the styles, fonts and icons. Thus the Basemap is ready with no network, and a Map tile gets `503` until the Object store answers again. An Artifact in frames (`distribution.md` D142) still needs the network. With an empty Cache, the process stops.
- **D116 Memory for each request.** Before a request executes, the server reserves 12 MB for it. If the requests can then use more than 2/3 of the memory, the new one waits for 5 s, then it gets `503`. One request can always execute.
- **D114 Writes wait for the disk.** The system cannot free the memory of a write before the bytes are on the disk. Thus the bytes that wait for the disk use at most 1/4 of the memory, and the next write waits. A write executes on its own thread, so the reads of the network do not wait for it.
- **D83 One hash per entry.** The Manifest has the `sha256` of each entry. The server compares it with the bytes before a Swap, and at the end of the background copy. If they are different, it does not use the Artifact, or it copies the file again. A load that fails starts again after a time that doubles, 1 h at most. Before this rule, the server used a damaged Index with no error.

## 6. Interfaces

### 6.1 Env vars

Each variable of pnex-atlas starts with `PNEX_ATLAS_`. Only the standard `AWS_*` variables keep their names.

| Var | Value | Default |
|---|---|---|
| `PNEX_ATLAS_ARTIFACT` | an Artifact (`s3://bucket/artifacts/geo-2026-W49.tar`, `file:///data/geo-2026-W49.tar`) or a Channel (`s3://bucket/channels/prod.json`). An `https://` URL is also possible, and `#part=<bytes>` is for an Artifact in parts (`distribution.md` D93). Several URLs or names (`fr be`) with a space between them give several regions (§3.4). It starts the Geocoder | none: the Geocoder is off |
| `PNEX_ATLAS_ROUTING_ARTIFACT` | the same for the Router (`routing.md`), for example `s3://bucket/artifacts/valhalla-2026-W53-be.tar`. One of the vars of the Services is necessary (D92) | none: the Router is off |
| `PNEX_ATLAS_BASEMAP_ARTIFACT` | the same for the Basemap, or a `.pmtiles` file (`basemap.md` §3.3) | none: the Basemap is off |
| `PNEX_ATLAS_TRANSIT_ARTIFACT` | the same for the Transit Service (`transit.md`) | none: the Transit Service is off |
| `PNEX_ATLAS_CHANNELS` | folder of the Channels for the names of the regions, for example `s3://my-bucket/atlas/channels` (`distribution.md` §3.4) | the public files on GitHub |
| `PNEX_ATLAS_SERVER_URL` | URL of the server for the clients, in the Styles of the Basemap (`basemap.md` §3.4) | from the headers of the request |
| `PNEX_ATLAS_ARTIFACT_POLL` | seconds between two reads of the Channel (`0` = no Swap) | `300` |
| `PNEX_ATLAS_CACHE_SIZE` | largest size of the Index and of the Tiles in the Cache (`40GiB`, `40Gi`, `40GB`, or a number of bytes). See §3.1 | none: all the Index and all the Tiles |
| `PNEX_ATLAS_COPY_SPEED` | largest speed of the copies of the start, for one second (`20MB`), if other applications use the disk (D132). A start is then longer | none: the full speed |
| `PNEX_ATLAS_CACHE_DIR` | the Cache folder. The libpostal model is also there | `/var/cache/geo` |
| `PNEX_ATLAS_LIBPOSTAL_DATA` | folder of the libpostal model, for a server with no access to GitHub. The server uses it if the Artifact has no model (D94) | none: a download of 763 MB to the Cache, one time |
| `PNEX_ATLAS_CREDENTIALS` | path of a JSON file with the credentials of each private source (D175) | none |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | S3 credentials | none (anonymous read) |
| `AWS_REGION` | S3 region | `us-east-1` |
| `AWS_ENDPOINT_URL` | S3-compatible endpoint (Garage, Scaleway, MinIO, …) | AWS |
| `AWS_ALLOW_HTTP` | `true` for a local endpoint without TLS | `false` |

The libpostal model uses about 1.2 GiB of page cache (memory map).

A source can be private. This applies to the three Services:

| Source | What the operator gives |
|---|---|
| Private Bucket (`s3://…`) | the `AWS_*` vars, for all the Buckets that are not in the credentials file |
| Some Buckets with different keys | one entry for each Bucket in the credentials file |
| `https://` with a Bearer token or a header with a key | one entry for the host in the credentials file |
| `https://` with a user and a password | `https://<user>:<password>@host/planet.pmtiles` (HTTP Basic) |

In the user and the password, write the special characters as in a URL, for example `%23` for `#`. The server refuses `http://`.

`PNEX_ATLAS_CREDENTIALS` gives the path of this file. For a host, the values are the headers. For a Bucket, they are the `AWS_*` vars:

```json
{
  "https://files.example.com": { "Authorization": "Bearer <token>" },
  "s3://other-bucket": {
    "AWS_ACCESS_KEY_ID": "<id>",
    "AWS_SECRET_ACCESS_KEY": "<key>",
    "AWS_REGION": "fr-par",
    "AWS_ENDPOINT_URL": "https://s3.fr-par.scw.cloud"
  }
}
```

An entry of a Bucket replaces all the `AWS_*` vars for this Bucket. The server reads the file one time for each source, thus a new key needs a new start.

**Caution:** Put the credentials file, or a URL that contains a password, in a `Secret`. Otherwise a person who can read the configuration gets the password.

The clients of the server do not need this password: the server reads the source for them.

Sizes accept the `KiB`, `MiB`, `GiB` and `TiB` units. The `AWS_*` vars are the standard vars that `object_store` reads.

`geo run` also reads `PNEX_ATLAS_ADDR`, the address of the HTTP port (default `127.0.0.1:4001`), and `PNEX_ATLAS_UI_DIR`, a folder that replaces the Dashboard of the binary (`ui.md` D166). In a container, set `PNEX_ATLAS_ADDR` to `0.0.0.0:4001`.

`PNEX_ATLAS_CLIENT_HEADER` is the header where the proxy writes the address of the client, for example `X-Forwarded-For` (`run.md` D85). Set it only behind a proxy that adds this address. Otherwise a client can choose its address. Behind a proxy without this var, all the clients are one client.

### 6.2 Examples

```sh
# Artifact from S3, with a copy in a local folder
PNEX_ATLAS_ARTIFACT=s3://geo/artifacts/geo-2026-W49.tar PNEX_ATLAS_CACHE_DIR=/srv/geo geo run

# Channel: the server changes to the new Artifact without a restart
PNEX_ATLAS_ARTIFACT=s3://geo/channels/prod.json PNEX_ATLAS_CACHE_DIR=/srv/geo geo run

# Public files of France, Belgium and Luxembourg
PNEX_ATLAS_ARTIFACT="fr be lu" PNEX_ATLAS_CACHE_DIR=/srv/geo geo run

# Artifact from the torrent, no S3
PNEX_ATLAS_ARTIFACT=file:///srv/geo-2026-W49.tar geo run
```

### 6.3 Bucket layout

| Key | Content | Written by |
|---|---|---|
| `sources/<source>/<version>/…` | copy of the Source files | `fetch-*` Stages |
| `places/<week>-<region>/` | Places table: one Parquet file per Partition, and the Attribution file | `publish` Stage |
| `stages/<stage>/<stage key>/…` | Stage outputs | each Stage (`build.md` D25) |
| `builds/<week>/manifest.json`, `builds/<week>/lock` | Build manifest, Build lock | each `geo` build command |
| `artifacts/geo-<week>-<region>.tar` | Artifact of the Geocoder | `publish` Stage |
| `artifacts/valhalla-<week>-<region>.tar` | Artifact of the Router | `valhalla-extract` Stage (`routing.md` §6.6) |
| `artifacts/basemap-<week>-<region>.tar` | Artifact of the Basemap | operator |
| `artifacts/geo-<week>-<region>.torrent` | torrent file | `publish` Stage |
| `sources/libpostal/<version>/…` | libpostal model, input of the Artifact | `fetch-libpostal` Stage |
| `latest-<region>.json` | last Artifact: key, sha256, torrent, magnet | `publish` Stage |
| `channels/<name>.json` | Channel: key of the Artifact in service (`prod`, `staging`, …) | operator or GitOps tool |

`<week>` is the ISO week, for example `2026-W49`.

### 6.4 Metrics

| Metric | Type |
|---|---|
| `geo_s3_range_reads_total` | counter |
| `geo_s3_bytes_total` | counter |
| `geo_cache_used_bytes` | gauge, only with a limit |
| `geo_cache_max_bytes` | gauge, only with a limit |

## 7. Remaining work

- Load the libpostal model of the new Artifact in a Swap, if a Week changes the model.
- `file://` Artifact (D174): libpostal, the SQLite files, the Rescue Index and the Tiles of the Router still have a copy in the Cache. Read them in place also.
- With a limit, the server does not check the bytes of the Index. One hash per Block is about one million hashes for the world. Do not put them in the Manifest: each start reads it. Find a form that does not slow the start.
- `/health/ready` gives `200` when the Pinned parts are here, before the end of the copy (`run.md` D106). In the test of France, the p95 was 8 s at first with 16 users (journal `2026-12-13-index-on-s3-load.md`). Measure it again with a cloud S3.
- Measure on a cloud S3. The measures used a local S3 with 20 ms of added delay and 100 MB/s.
- Choose the S3 provider for the public Bucket and the cost of the egress. This is the user's choice.
- `doc` out of the Index (journal `2026-12-11-index-size-belgium.md`): `docs.bin` with postcard records in zstd blocks is 615 MiB for Belgium, and the Index is 16 % smaller in all. The file can have its own Cache policy. The user must choose if the Artifact keeps `doc` in the Index or in a separate Component.
- Zero-copy reads with rkyv and mmap: with no compression, `docs.bin` is 10.1 GiB for Belgium, 16 times the zstd file. In exchange, `/v1/place` gives 56 % more requests per second. The code of these two tests is not in the repository now. The user must choose between the disk space and this throughput.
