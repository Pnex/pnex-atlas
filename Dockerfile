# syntax=docker/dockerfile:1
# The Run image (`docs/architecture/deployment.md`): the `geo` binary on distroless. The data comes from PNEX_ATLAS_ARTIFACT.
FROM rust:1-trixie AS builder
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/src/target \
    cargo build --release --locked -p geo && cp target/release/geo /geo
RUN mkdir /cache

# The same Debian as the builder: the binary needs its glibc.
FROM gcr.io/distroless/cc-debian13:nonroot AS run
COPY --from=builder /geo /geo
COPY LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.md /licenses/
# A new volume takes the owner of this folder.
COPY --from=builder --chown=nonroot:nonroot /cache /var/cache/geo
ENV PNEX_ATLAS_ADDR=0.0.0.0:4001
EXPOSE 4001
VOLUME /var/cache/geo
ENTRYPOINT ["/geo"]
CMD ["run"]
