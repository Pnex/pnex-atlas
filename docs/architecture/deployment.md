# Deployment

| Topic | Doc |
|---|---|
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
| `builder` | `rust:1-trixie` | compile `geo` | not published |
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
| The world, on a Kubernetes node | 2.6 s, 14.5 s | 1.4 s, 3.3 s | 9.7 s, 0.2 s (Paris to Lyon) |

- The world used 20 GB of disk: 8 GB for the Cache limit and 12 GB for the other files. A larger limit makes fewer reads of the Object store.
- A larger country needs more disk: 13 GB for France (`storage.md` §3.1).
- The world was ready after 22 minutes, with `PNEX_ATLAS_COPY_SPEED=10MB`. Without this limit, it was ready in 2 minutes on a cloud node.
- The world operates with 1 GB, but it is slower (`run.md` D137).
- A long bicycle route can need more than one request (`routing.md` §7).
- These values are for some users. Measure the load before you open the service to the public.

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

## 6. Interfaces

| Folder | Content |
|---|---|
| `Dockerfile` | targets `builder`, `run`, `build` |
| `pnex-deploy`, `helm/pnex-atlas/` | Helm chart of the Run: `Deployment`, `Service`, `Ingress`. Its README gives the values |
| `deploy/compose.yaml` | Run on a VM |
| `deploy/systemd/` | Build timer on a VM |

## 7. Remaining work

- Access of the clients: API keys, and a limit of requests for each key. Atlas has neither today, thus a public server needs a proxy that controls the access. D85 only shares the server between the clients.
- The user must choose the cluster (provider, node types of the Build pool).
- The repository needs the secrets `DOCKER_USERNAME` and `DOCKER_TOKEN` before the first tag.
- Measure the start time of a Run pod (Cache profiles of `storage.md` §3.1) to set the startup probe limit.
- Write the target `build`, the `CronJob` of the Build and the systemd timer.
- Add a `HorizontalPodAutoscaler` to the chart after a load test on a cluster. A new pod loads the full Artifact first, thus it helps only after some minutes.
- The CI starts the image on arm64, but no test reads an Artifact there.

### 7.1 Offline application (D98)

No code exists. No test shows that the binary compiles for Android, iOS or Windows. Do these steps in this order:

1. On a Linux computer with no network, start the three Services on one region. Record each network access that fails.
2. Compile the server as a library for each target. Valhalla (C++) is the largest unknown. The Geocoder can go first, because the `routing` feature is optional.
3. Measure the memory, the disk and the start time on a real phone.
4. Make the application: MapLibre Native for the map, and calls in the process for the Services.

| Subject | Problem | Next |
|---|---|---|
| libpostal model | 763 MB to download, about 1.2 GiB of page cache, and no license text (`licensing.md` D94) | Test the new address parser (`run.md` D53) in its place |
| Size | One region has three Artifacts | Measure Belgium, then select what a phone can omit |
| Disk | A `file://` Artifact is copied to the Cache | Read it in place (`storage.md` §7) |
| Updates | The `sha256` finds a damaged file, but it does not prove the origin | Sign the Manifest, and keep the last Artifact for a rollback |
| Licenses | An application distributes the data and the code to the public | Add ODbL and the application stores to the legal check (`licensing.md` §7) |

The application is a base for many uses. Some examples are rescue teams, defense, plants, and farm machines that drive alone. Thus it has no rule for one sector:

- A machine with no screen uses the Services with no map. The target is Linux arm64.
- A machine can use the data to plan its work. It must not use the data as its only source to move or to avoid an obstacle. Open data can be wrong or old.
- The team that makes the final product does the certification for its sector.
- The product must know the Week of the data. The header `X-Geo-Artifact` (`storage.md` §4) gives it.
- PNeX Atlas gives the map, the addresses and the routes. The final product adds the rest: the position from GPS, the control of the machine, and its own data on the map (fields, sensors, missions).
- The product must credit OpenStreetMap for the map, the Geocoder and the Router. With no screen, put the credit in its documentation, and include this case in the legal check.
