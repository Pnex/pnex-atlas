# syntax=docker/dockerfile:1
# The Run image (`docs/architecture/deployment.md`): the `geo` binary, with the Dashboard in it, on distroless. The data comes from PNEX_ATLAS_ARTIFACT.
# The Dashboard (docs/architecture/ui.md): the version of `dx` is the version of the crate `dioxus`.
FROM rust:1-trixie AS ui
ARG DX=0.7.10
RUN rustup target add wasm32-unknown-unknown \
    && case "$(uname -m)" in \
        x86_64) hash=4363e4ed2a3f1eb7f4d38d2d59aed59ce43271c44c16b425e92c89a64761fbe7 ;; \
        aarch64) hash=8f1a17d3218700ffbe15e6540d936a178b2556fc801121a31082e3ba4ab9ef55 ;; \
    esac \
    && curl -fsSL --retry 5 -o /tmp/dx.tar.gz "https://github.com/DioxusLabs/dioxus/releases/download/v$DX/dx-$(uname -m)-unknown-linux-gnu.tar.gz" \
    && echo "$hash  /tmp/dx.tar.gz" | sha256sum -c - \
    && tar xzf /tmp/dx.tar.gz -C /usr/local/bin && rm /tmp/dx.tar.gz
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    cd crates/ui && dx build --platform web --release --locked && cp -r ../../target/dx/ui/release/web/public /ui && test -s /ui/index.html

FROM rust:1-trixie AS builder
# Valhalla (docs/architecture/routing.md D49). It reads the decimal separator and the time format of a language from the
# locales of the system: the list is the `posix_locale` of its `locales/*.json`.
RUN apt-get update && apt-get install -y --no-install-recommends clang cmake libboost-dev libprotobuf-dev locales pkg-config protobuf-compiler zlib1g-dev \
    && rm -rf /var/lib/apt/lists/* \
    && for l in ar_SA bg_BG ca_ES cs_CZ da_DK de_DE el_GR en_AU en_GB en_US es_ES et_EE fi_FI fr_FR he_IL hi_IN hu_HU it_IT ja_JP ko_KR \
        mn_MN nb_NO nl_NL pl_PL pt_BR pt_PT ro_RO ru_RU sk_SK sl_SI sv_SE tr_TR uk_UA vi_VN zh_CN; do localedef -i $l -f UTF-8 $l.UTF-8 || exit 1; done \
    && mkdir /lib-run && cp -L /usr/lib/*-linux-gnu/libprotobuf-lite.so.32 /usr/lib/*-linux-gnu/libz.so.1 /lib-run/
WORKDIR /src
COPY . .
COPY --from=ui /ui /ui
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/src/target \
    PNEX_ATLAS_UI_FILES=/ui cargo build --release --locked -p geo --features routing && cp target/release/geo /geo \
    && mkdir /licenses && cd vendor && find valhalla vroom nigiri \( -iname 'license*' -o -name COPYING \) -type f -exec cp --parents {} /licenses/ \; \
    && for p in libprotobuf-lite32t64 zlib1g libboost-dev locales; do cp -L /usr/share/doc/$p/copyright /licenses/$p.txt || exit 1; done
RUN mkdir /cache

# The same Debian as the builder: the binary needs its glibc.
FROM gcr.io/distroless/cc-debian13:nonroot AS run
COPY --from=builder /geo /geo
COPY --from=builder /lib-run /usr/local/lib
COPY --from=builder /usr/lib/locale/locale-archive /usr/lib/locale/locale-archive
ENV LD_LIBRARY_PATH=/usr/local/lib
COPY LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.md /licenses/
COPY --from=builder /licenses /licenses
COPY crates/ui/style/fonts-OFL.txt /licenses/ibm-plex.txt
# A new volume takes the owner of this folder.
COPY --from=builder --chown=nonroot:nonroot /cache /var/cache/geo
ENV PNEX_ATLAS_ADDR=0.0.0.0:4001
# D113: without a limit, glibc keeps up to 64 MB of free memory for each thread. With 2 arenas, the threads wait for each other (D161).
ENV MALLOC_ARENA_MAX=8 MALLOC_MMAP_THRESHOLD_=262144
EXPOSE 4001
VOLUME /var/cache/geo
ENTRYPOINT ["/geo"]
CMD ["run"]
