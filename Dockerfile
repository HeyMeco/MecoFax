# syntax=docker/dockerfile:1.7
# MecoFax — multi-arch image (linux/amd64, linux/arm64).
# Build:  docker buildx build --platform linux/amd64,linux/arm64 -t mecofax:latest .

# ---------- web UI ----------
FROM --platform=$BUILDPLATFORM node:22-alpine AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

# ---------- Rust (cross-compiled on the build platform, fully static musl binary) ----------
FROM --platform=$BUILDPLATFORM rust:1-bookworm AS build
ARG TARGETARCH
# Extra rustc flags, e.g. to build for one machine instead of any CPU of the architecture:
#   --build-arg EXTRA_RUSTFLAGS="-C target-cpu=cortex-a76"   (RK3588; also runs on its A55 cores)
ARG EXTRA_RUSTFLAGS=""
RUN case "$TARGETARCH" in \
      amd64) echo x86_64-unknown-linux-musl > /target ;; \
      arm64) echo aarch64-unknown-linux-musl > /target ;; \
      *) echo "unsupported arch $TARGETARCH" && exit 1 ;; \
    esac && rustup target add "$(cat /target)"
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY assets ./assets
COPY --from=web /web/dist ./web/dist
# Pure Rust, no C: link with the bundled rust-lld and musl's self-contained CRT.
# Enforce "no C": any build script that tries to invoke a C compiler fails the build.
ENV CC=/bin/false CXX=/bin/false AR=/bin/false
# musl provides dlopen() & co. inside libc.a; libloading (via turso_core) still asks for -ldl,
# so supply an empty libdl.a (just the ar magic header — no C, no ar needed).
RUN mkdir -p /musl-stubs && printf '!<arch>\n' > /musl-stubs/libdl.a
ENV RUSTFLAGS="-C linker=rust-lld -C link-self-contained=yes -C target-feature=+crt-static -L native=/musl-stubs"
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,id=target-$TARGETARCH,sharing=locked \
    RUSTFLAGS="$RUSTFLAGS $EXTRA_RUSTFLAGS" \
    cargo build --release --locked -p mecofax --target "$(cat /target)" \
 && cp "target/$(cat /target)/release/mecofax" /mecofax \
 && mkdir /empty

# ---------- runtime ----------
# The binary is fully static and self-contained (TLS root certificates and the time zone
# database are compiled in), so the runtime image needs no OS packages at all.
FROM gcr.io/distroless/static-debian12:nonroot
COPY --from=build --chown=65532:65532 /mecofax /usr/local/bin/mecofax
COPY --from=build --chown=65532:65532 /empty /data
COPY --from=build --chown=65532:65532 /empty /mnt/faxes
USER 65532:65532
ENV MECOFAX_DATA_DIR=/data \
    MECOFAX_LISTEN=0.0.0.0:8080 \
    MECOFAX_FORWARD_ROOTS=/mnt \
    MECOFAX_DOCKER=1
VOLUME ["/data"]
EXPOSE 8080 5060/udp 40000-40100/udp
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s \
  CMD ["/usr/local/bin/mecofax", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/mecofax"]
