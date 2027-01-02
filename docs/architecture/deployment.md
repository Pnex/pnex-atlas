# Deployment

| Topic | Doc |
|---|---|
| Select a deployment, with examples | §3.5 to §3.8 |
| Lexicon | `overview.md` §2 |
| Env vars of the Run | `storage.md` §6.1 |
| Start and readiness | `run.md` §3.6 |
| Build machine | `build.md` §3.3 |

## 1. Summary

pnex-atlas has two container images: one for the Run and one for the Build. The Run image contains the `geo` binary and its runtime files. The Build image adds the external tools. The target platforms are Kubernetes, and Docker on a VM. The two platforms use the same images and the same env vars.

## 2. Concepts

- **Run image**: the image of the Run. It contains the `geo` binary with Valhalla linked, its two shared libraries (protobuf, zlib) and the locales.
- **Build image**: the Toolbox image of `build.md` §2. It contains `geo`, `osmium-tool`, the Valhalla tools, Node.js, `pelias/acceptance-tests` and the `Taskfile.yml`.
- **Build pool**: the Kubernetes nodes of the Build. They have a large local NVMe and scale to zero between two Builds.
- **Artifact change**: a new value of `PNEX_ATLAS_ARTIFACT` or `PNEX_ATLAS_ROUTING_ARTIFACT`, or a new key in the Channel (`storage.md` §3.3).

```mermaid
---
config:
  layout: elk
---
flowchart LR
    src[Dockerfile, one file] --> runimg[Run image]
    src --> buildimg[Build image]
    buildimg --> cron[Weekly Build: CronJob or timer]
    cron --> bucket[(Bucket)]
    bucket --> run[Run: Deployment or container]
    runimg --> run
```

## 3. Operation

### 3.1 Images

One `Dockerfile`. The targets `builder` and `run` exist:

| Target | Base | Content | Use |
|---|---|---|---|
| `builder` | `rust:1-trixie` | compile `geo`, with the Dashboard of the target `ui` | not published |
| `run` | `gcr.io/distroless/cc-debian13:nonroot` | `geo`, protobuf, zlib, the locales of Valhalla, the licenses | Run |
| `build` (not written) | Debian slim | `geo`, `osmium-tool`, Valhalla tools, Node.js, `acceptance-tests`, `task` | Build |

- The Run image has no shell and no package manager. Thus it has a small attack surface and a small size: 46 MB compressed.
- The process has the user id 65532. `SIGTERM` stops it after the last response, or immediately during the load.
- The libpostal model is not in the Run image. It is in the Artifact, or the server downloads it (`licensing.md` D94).
- The Run image is multi-arch (amd64, arm64): `docker.io/shanisma/pnex-atlas`. The workflow `image.yml` pushes it for a tag `v<version>`, where `<version>` is the one of `crates/geo/Cargo.toml`. The chart uses the same version.

### 3.2 Kubernetes

```mermaid
---
config:
  layout: elk
---
flowchart TD
    cj[CronJob: weekly Build] --> pool[Build pool node]
    pool --> bucket[(Bucket)]
    bucket --> dep[Deployment: Run]
    dep --> svc[Service]
    svc --> ing[Ingress]
    dep --> hpa[HorizontalPodAutoscaler]
```

- **Run**: a `Deployment`. The chart `pnex-atlas` of the repository `pnex-deploy` gives it (D89).
  - Liveness probe on `/health/live`, readiness probe on `/health/ready`.
  - `PNEX_ATLAS_CACHE_DIR` on a volume of the pod (`emptyDir`, or a volume of a `StorageClass`), with space for two Artifacts. The Cache is a cache: a new pod can start with an empty folder.
  - Memory and disk: select a Cache profile (`storage.md` §3.1). §3.4 gives the smallest values.
  - The HTTP port opens before the load (`run.md` D106). The readiness probe keeps the clients away until all the regions are in service.
  - Rolling update with `maxUnavailable: 0`. An Artifact change is a rolling update: the new pods become ready before the old pods stop.
  - S3 credentials in a `Secret` that the operator makes.
  - `PNEX_ATLAS_CLIENT_HEADER` gives the header of the Ingress with the address of the client (`storage.md` §6.1).
- **Build**: a `CronJob` with `concurrencyPolicy: Forbid`, on the Build pool. The job executes `task build WEEK=<week>`. The work folder is on the local NVMe of the node (`emptyDir`), so it disappears with the pod (`build.md` D40).

### 3.3 Docker on a VM

- **Run**: one container from the Run image, with `--restart unless-stopped`, the env vars in an env file, and a local folder for `PNEX_ATLAS_CACHE_DIR`. `deploy/compose.yaml` gives the same configuration, with a read-only root file system:

```sh
PNEX_ATLAS_ARTIFACT=s3://bucket/channels/prod.json docker compose -f deploy/compose.yaml up -d --build
```

- **Build**: a systemd timer on a temporary VM starts the Build image with `task build`. The VM stops at the end (`build.md` D28).
- Docker log rotation (`max-size`, `max-file`) is necessary. Otherwise the logs fill the disk.

### 3.4 Minimum system

These are the smallest values for the Geocoder and the Router together. The searches and the car routes of the tests had no error with them.

| Data | Memory | Processor | Disk | `PNEX_ATLAS_CACHE_SIZE` |
|---|---|---|---|---|
| One small country (Switzerland) | 512 MB | 1 core | 5 GB | empty |
| The world | 2 GB | 2 cores | 25 GB | `8GB` |

The measures of 2026-12-28, with 40 new texts from 4 clients:

| Data | New search (median, longest) | Same search again (median, longest) | Car route, first and next |
|---|---|---|---|
| Switzerland, on a computer | 0.1 s, 0.3 s | 0.1 s, 0.2 s | 5.7 s, 1.1 s (Geneva to Zurich) |
| The world, on a computer | 1.8 s, 10.8 s | 0.6 s, 1.1 s | 7.3 s, 0.1 s (Paris to Lyon) |

- The world used 20 GB of disk: 8 GB for the Cache limit and 12 GB for the other files. A larger limit makes fewer reads of the Object store.
- A larger country needs more disk: 13 GB for France (`storage.md` §3.1).
- The world was ready after 22 minutes, with `PNEX_ATLAS_COPY_SPEED=10MB`. Without this limit, it was ready in 2 minutes on a cloud node.
- The world operates with 1 GB, but it is slower (`run.md` D137).
- A long bicycle route can need more than one request (`routing.md` §7).
- These values are for some users. Measure the load before you open the service to the public.

### 3.5 Select a deployment

The image is the same for each deployment. Answer two questions: where the server executes, and where its files are.

```mermaid
---
config:
  layout: elk
---
flowchart TD
    where{How many machines?} -- one --> alone[Standalone: Docker or Compose]
    where -- more than one --> cluster[Cluster: Helm chart]
    alone --> disk{Is there a disk for the Cache?}
    cluster --> disk
    disk -- no --> mem[Cache in memory]
    disk -- smaller than the data --> small[Cache with a limit]
    disk -- larger than the data --> all[Cache with no limit]
```

| You want | Deployment | Data | Example |
|---|---|---|---|
| A test, or one country | standalone | public files | §3.6, first |
| Your own Bucket, for one server | standalone | your Bucket | §3.6, second |
| No network after the first copy of the files | standalone | `file://` | §3.6, third |
| No stop during an update, more clients | cluster | your Bucket | §3.7 |
| No disk | standalone or cluster | public files or your Bucket | §3.6 and §3.7 |
| Many addresses in one file | one of the above | the same | §3.8 |

For the world in production, use your own Bucket. GitHub can refuse the reads when they are too many, and it gives no service level.

The memory and the disk give the speed. This table is for the Geocoder and the Router of the world:

| Speed | Memory | Disk | `PNEX_ATLAS_CACHE_SIZE` | What to expect |
|---|---|---|---|---|
| Slow | 1 GB | 25 GB | `8GB` | Correct answers, but the server reads the disk again for many searches |
| Minimum for a service | 2 GB | 25 GB | `8GB` | A new search takes some seconds. The next ones take less than 1 s |
| Fewer reads of S3 | 2 GB | 60 GB | `45GB` | The same memory, and more searches that do not wait for the network |
| Fast | 64 GB | 105 GB | `76GiB` | The hot files stay in memory (`storage.md` §3.1). Use 0.2.27 or later: before it, the Geocoder could fail at the start |
| Fastest | 64 GB or more | 600 GB, local NVMe | empty | All the files are on the disk. After the first copy, no search and no route waits for S3 |

For the fastest profile:

- The world has about 250 GB of files. The Geocoder has 133 GB, the Tiles have 105 GB, and the other files have about 12 GB.
- 64 GB of memory keep the 39 GB of hot files. More memory keeps more files. With more than 250 GB, all the files can stay in memory.
- Use a local NVMe disk. A network disk with 5,000 reads per second was the limit in the tests.
- A Swap needs space for two Artifacts (`storage.md` §3.3), thus about 500 GB. The disk of 600 GB keeps a margin.
- These sizes come from the size of the files. No load test measured this profile with the world.

For one country, the values are smaller. §3.4 gives the minimum, and `storage.md` §3.1 gives the measures of France. If the disk is larger than the data, leave `PNEX_ATLAS_CACHE_SIZE` empty.

### 3.6 Examples: standalone

The quick start, with the four types of files for Vermont (USA). `deploy/quickstart.yaml` copies the map and the relief to a volume, then it starts the server (D190):

```sh
curl -LO https://raw.githubusercontent.com/Pnex/pnex-atlas/main/deploy/quickstart.yaml
docker compose -f quickstart.yaml up
```

One country from the public files, with all the files on the disk:

```sh
docker run -d --restart unless-stopped --memory 2g -p 4001:4001 -v atlas:/var/cache/geo \
  -e PNEX_ATLAS_ARTIFACT=ch -e PNEX_ATLAS_ROUTING_ARTIFACT=ch \
  shanisma/pnex-atlas
```

The world from your Bucket, with a small disk. `s3.env` contains the `AWS_*` vars (`storage.md` §6.1), and `distribution.md` §3.4 gives the command that fills the Bucket:

```sh
docker run -d --restart unless-stopped --memory 2g -p 4001:4001 -v atlas:/var/cache/geo --env-file s3.env \
  -e PNEX_ATLAS_CHANNELS=s3://my-bucket/atlas/channels \
  -e PNEX_ATLAS_ARTIFACT=world -e PNEX_ATLAS_ROUTING_ARTIFACT=world \
  -e PNEX_ATLAS_CACHE_SIZE=8GB \
  shanisma/pnex-atlas
```

Files on the local disk, with no S3. The public files are in parts: put the parts of one Artifact together with `cat <name>.tar.0* > <name>.tar`. The server copies the files to the Cache, thus the disk needs space for two times their size. At the first start, the server also downloads the libpostal model. For a server with no network, `PNEX_ATLAS_LIBPOSTAL_DATA` gives the folder of the model. Without the model, the server works, and the search uses only the Parser:

```sh
docker run -d --restart unless-stopped --memory 2g -p 4001:4001 -v atlas:/var/cache/geo -v /srv/atlas:/data:ro \
  -e PNEX_ATLAS_ARTIFACT=file:///data/geo-2027-W05-ch.tar \
  -e PNEX_ATLAS_ROUTING_ARTIFACT=file:///data/valhalla-2027-W05-ch.tar \
  shanisma/pnex-atlas
```

No disk, all the data from S3. The Cache folder is in memory, thus its size is a part of the memory of the container:

```sh
docker run -d --restart unless-stopped --memory 6g -p 4001:4001 \
  --tmpfs /var/cache/geo:size=5g,uid=65532,gid=65532 \
  -e PNEX_ATLAS_ARTIFACT=ch -e PNEX_ATLAS_ROUTING_ARTIFACT=ch \
  -e PNEX_ATLAS_CACHE_SIZE=1GB \
  shanisma/pnex-atlas
```

- This example used 2.5 GB of memory after six searches and one matrix (2026-12-29).
- A restart starts with an empty Cache. The first searches are then slow again.
- For the world, a small disk is better: the files with no limit need about 12 GB, and here they are in memory.

With Compose, put the same vars in `deploy/.env`, then start the public image:

```sh
PNEX_ATLAS_IMAGE=shanisma/pnex-atlas docker compose -f deploy/compose.yaml up -d
```

#### Map and relief of a region

`pmtiles extract` copies the area of one region from the public files of Protomaps and Mapterhorn. It reads only the parts that it needs. Protomaps keeps its daily files for about one week, thus use the date of yesterday.

1. Find the area: the smallest longitude, the smallest latitude, the largest longitude, the largest latitude. This example is Luxembourg.
2. Make the two files:

   ```sh
   mkdir atlas-map && cd atlas-map
   area=5.7,49.4,6.6,50.2
   extract() { docker run --rm -u "$(id -u)" -v "$PWD:/data" protomaps/go-pmtiles extract "$@" --bbox=$area; }
   extract https://build.protomaps.com/20270101.pmtiles /data/map.pmtiles
   extract https://download.mapterhorn.com/planet.pmtiles /data/relief.pmtiles --maxzoom=11
   curl -LO https://github.com/Pnex/pnex-atlas/releases/download/quickstart/basemap.tar
   ```

3. Start the server with the three files. `basemap.tar` has the styles, the fonts and the icons:

   ```sh
   docker run -p 4001:4001 -v atlas:/var/cache/geo -v "$PWD:/data:ro" \
     -e PNEX_ATLAS_ARTIFACT=lu -e PNEX_ATLAS_ROUTING_ARTIFACT=lu \
     -e PNEX_ATLAS_BASEMAP_ARTIFACT="file:///data/map.pmtiles file:///data/relief.pmtiles file:///data/basemap.tar" \
     shanisma/pnex-atlas
   ```

For the full planet, put the two files on your Bucket (`basemap.md` §3.3). The server does not copy them to its disk.

### 3.7 Examples: cluster

The chart makes one `Deployment`. Each pod has its own Cache and reads the Bucket directly. The pods share no state, thus you can add pods without a change of configuration.

```sh
kubectl create namespace atlas
kubectl -n atlas create secret generic atlas-s3 --from-env-file=s3-keys.env   # AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY
helm -n atlas install atlas pnex-atlas --repo https://pnex.github.io/pnex-deploy -f values.yaml
```

The world on two pods, with a disk of the node:

```yaml
artifact: world
routingArtifact: world
channels: s3://my-bucket/atlas/channels
s3:
  endpoint: https://s3.example.com   # empty for AWS
  region: us-east-1
  existingSecret: atlas-s3
replicas: 2
cache:
  size: 25Gi      # the volume of each pod
  limit: 8GB      # the search files and the Tiles on this volume
startupSeconds: 7200
clientHeader: X-Forwarded-For        # only behind a proxy that writes it
ingress:
  enabled: true
  host: atlas.example.com
```

Change these values for the other cases:

| Case | Values |
|---|---|
| Volume of a `StorageClass`, not the disk of the node | `cache.storageClass: <name>` |
| Cache that stays after an upgrade | `cache.persistent: true` |
| No disk, one country such as France | `cache: { inMemory: true, size: 8Gi, limit: 3GB }`, and a memory limit of `10Gi` |
| Fast searches of the world | `cache: { size: 105Gi, limit: 76Gi }`, and a memory limit of `64Gi` |
| Fastest searches and routes of the world | `cache: { size: 600Gi, limit: "" }` on a local NVMe disk, and a memory limit of `64Gi` or more |
| Nodes that other applications use | `extraEnv: [{ name: PNEX_ATLAS_COPY_SPEED, value: 10MB }]`. The start is longer |
| One group of pods for each Service | two installs of the chart: one with `artifact`, one with `routingArtifact` |

- With `inMemory`, the memory limit must be larger than `cache.size`. Otherwise Kubernetes stops the pod.
- The volume of a pod disappears with the pod. A new pod copies its files again, and it gets no request before it is ready.
- With `cache.persistent`, the volume stays, and an upgrade copies only the new data. The pods change one after the other. With one replica, the service stops for the time of a start. Helm does not delete these volumes.
- Kubernetes keeps its database on the disk of the node. Do not put the Cache of the world on this disk if it is slow and other applications use the node.
- An overload gives `503` with `Retry-After`, not a stop (`run.md` D82, D113). Add processors or pods when the clients get `503`.

### 3.8 Many addresses in one file

Send a CSV file to `/addok/search/csv` (`run.md` D155). The answer is the same file, with the position, the label and the score of each row:

```sh
curl -F data=@addresses.csv -F columns=street -F columns=city -F postcode=zip \
  http://localhost:4001/addok/search/csv > result.csv
```

- `columns` gives the columns of the address, in order. `postcode` gives the column of the postcode, as a filter.
- `/addok/reverse/csv` does the opposite work: the file has the columns `latitude` and `longitude`.
- One request has about 25 s. On Luxembourg, a laptop does about 1,000 rows in one second. If the answer is `413`, cut the file into smaller files.
- `result_score` is the share of the words of the row that are in the result. A row with 0.5 or less stays empty. `min_score` changes this limit.
- For a large file, start a second server for this work, and stop it at the end. The clients of the first server then keep their speed. Sort the file by country and city: the next searches use the same Blocks.
- For the times and the distances between many places, send one request to `/sources_to_targets` of the Router, not one route for each pair (`routing.md` §6.1).

## 4. Requirements

1. The Run image must contain only `geo` and its runtime libraries.
2. The Run and the Build must use the same `geo` version for one Artifact. The Manifest gives this version, and `geo run` must refuse an Artifact with an incompatible format version.
3. An Artifact change must not stop the service: the new Run must be ready before the old Run stops.
4. Two Builds of one Week must never execute at the same time (`concurrencyPolicy: Forbid`, and the Bucket lock of `build.md`).
5. The Run must write to the disk only in its two folders (`storage.md` §4). The container root file system must be read-only.

## 5. Decisions

- **D44 Two images from one Dockerfile.** A minimal Run image (distroless or scratch) and a Build image with the external tools.
- **D45 Kubernetes and Docker, same images.** Run as a `Deployment` with probes (chart of D89), Build as a `CronJob` on a node pool that scales to zero. For a VM: a Compose file for the Run and a systemd timer for the Build. The deployment itself (`helm upgrade`, Channel change) is the work of the operator or of the GitOps tool, not of a task in the repository.
- **D89 The Helm chart is in `pnex-deploy`.** The chart `helm/pnex-atlas` is with the other PNeX charts, and the CI of that repository publishes it. This repository keeps the `Dockerfile` and the Compose file.

- **D98 Offline application is a target.** One application will contain the map, the Geocoder and the Router, and will work with no network. The targets are Android, iOS, Windows and Linux arm64 for autonomous machines. It must use the same crates and the same Artifacts as the Run. It comes after the Basemap (`basemap.md` D97).
- **D190 A quick start with one small region.** The Release `quickstart` has the map and the relief of Vermont, and the styles. Its names do not change, and the weekly Build does not touch it. Vermont has mountains, all its files are small, and the licenses of its sources permit the copy. The planet stays with its projects (D99).

## 6. Interfaces

| Folder | Content |
|---|---|
| `Dockerfile` | targets `builder`, `run`, `build` |
| `pnex-deploy`, `helm/pnex-atlas/` | Helm chart of the Run: `Deployment`, `Service`, `Ingress`. Its README gives the values |
| `deploy/compose.yaml` | Run on a VM |
| `deploy/systemd/` | Build timer on a VM |

## 7. Remaining work

- Access of the clients: API keys, and a limit of requests for each key. Atlas has neither today, thus a public server needs a proxy that controls the access. The proxy must also have a time limit for the headers of a request, because the server has none. 5000 clients that do not complete their headers use 71 MB, and the other requests keep their speed. D85 only shares the server between the clients.
- The user must choose the cluster (provider, node types of the Build pool).
- Measure the start time of a Run pod (Cache profiles of `storage.md` §3.1) to set the startup probe limit.
- Write the target `build`, the `CronJob` of the Build and the systemd timer.
- Add a `HorizontalPodAutoscaler` to the chart after a load test on a cluster. A new pod loads the full Artifact first, thus it helps only after some minutes.
- The CI starts the image on arm64, but no test reads an Artifact there.

### 7.1 Offline application (D98)

The three Services work on a Linux computer with no network (journal `2027-01-02-start-with-no-network.md`). The application has no code. No test shows that the binary compiles for Android, iOS or Windows. Do these steps in this order:

1. Compile the server as a library for each target. Valhalla (C++) is the largest unknown. The Geocoder can go first, because the `routing` feature is optional.
2. Measure the memory, the disk and the start time on a real phone.
3. Make the application: MapLibre Native for the map, and calls in the process for the Services.

| Subject | Problem | Next |
|---|---|---|
| libpostal model | 763 MB to download, about 1.2 GiB of page cache, and no license text (`licensing.md` D94) | Test the new address parser (`run.md` D53) in its place |
| Size | One region has three Artifacts | Measure Belgium, then select what a phone can omit |
| Disk | A `file://` Artifact has its Index in place, but the other parts are copied to the Cache | Read them in place (`storage.md` §7) |
| Updates | The `sha256` finds a damaged file, but it does not prove the origin | Sign the Manifest, and keep the last Artifact for a rollback |
| Licenses | An application distributes the data and the code to the public | Add ODbL and the application stores to the legal check (`licensing.md` §7) |

The application is a base for many uses. Some examples are rescue teams, defense, plants, and farm machines that drive alone. Thus it has no rule for one sector:

- A machine with no screen uses the Services with no map. The target is Linux arm64.
- A machine can use the data to plan its work. It must not use the data as its only source to move or to avoid an obstacle. Open data can be wrong or old.
- The team that makes the final product does the certification for its sector.
- The product must know the Week of the data. The header `X-Geo-Artifact` (`storage.md` §4) gives it.
- PNeX Atlas gives the map, the addresses and the routes. The final product adds the rest: the position from GPS, the control of the machine, and its own data on the map (fields, sensors, missions).
- The product must credit OpenStreetMap for the map, the Geocoder and the Router. With no screen, put the credit in its documentation, and include this case in the legal check.
