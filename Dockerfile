ARG TARGETARCH

FROM rust:1.100.1-slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578 AS rust
WORKDIR /src
COPY rust-toolchain.toml ./
RUN rustup toolchain install

FROM rust AS build
ENV CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_BUILD_JOBS=4
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo build --release --locked --bin dian-server \
 && install -D -m 0755 target/release/dian-server /out/dian-server

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS runtime
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates poppler-utils \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --system --gid 10001 dian \
 && useradd --system --uid 10001 --gid dian --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin dian \
 && install -d -o dian -g dian -m 0700 /var/lib/dian-server
COPY --from=build /out/dian-server /usr/local/bin/dian-server
USER 10001:10001
ENV BIND_ADDRESS=0.0.0.0:8080 STORAGE_PATH=/var/lib/dian-server PDFTOTEXT_PATH=/usr/bin/pdftotext
VOLUME ["/var/lib/dian-server"]
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/dian-server"]

FROM scratch AS tools-amd64
ADD --checksum=sha256:d01fe75620737e7319bedcee93cd3a44d312ed0c0702cff6d4ea3e1a1f98b482 https://github.com/taiki-e/cargo-llvm-cov/releases/download/v0.9.4/cargo-llvm-cov-x86_64-unknown-linux-gnu.tar.gz /cargo-llvm-cov.tar.gz
ADD --checksum=sha256:b77993532b253fcbf550996d7716465ec3d734d4e74e7f87bfb65a19add0fb59 https://github.com/rustsec/rustsec/releases/download/cargo-audit%2Fv0.23.0/cargo-audit-x86_64-unknown-linux-gnu-v0.23.0.tgz /cargo-audit.tgz

FROM scratch AS tools-arm64
ADD --checksum=sha256:ec696360f94e7fca7ab941f4ac234edb5e6172c3132eff7fd6458b240f8d22b9 https://github.com/taiki-e/cargo-llvm-cov/releases/download/v0.9.4/cargo-llvm-cov-aarch64-unknown-linux-gnu.tar.gz /cargo-llvm-cov.tar.gz
ADD --checksum=sha256:00eff3158429b9629abe8748e971f29f99ee53d4cff54a25072cbb15167bdda8 https://github.com/rustsec/rustsec/releases/download/cargo-audit%2Fv0.23.0/cargo-audit-aarch64-unknown-linux-gnu-v0.23.0.tgz /cargo-audit.tgz

FROM tools-${TARGETARCH} AS tools

FROM rust AS test
RUN apt-get update \
 && apt-get install -y --no-install-recommends procps \
 && rm -rf /var/lib/apt/lists/* \
 && ln -s "$(rustc --print sysroot)/lib/rustlib/$(rustc --print host-tuple)/bin/gcc-ld/ld.lld" /usr/local/bin/ld.lld \
 && groupadd --gid 10001 tester \
 && useradd --uid 10001 --gid tester --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin tester \
 && install -d -o tester -g tester -m 0700 /cargo /target /reports
RUN --mount=from=tools,target=/tools \
    tar -xzf /tools/cargo-llvm-cov.tar.gz --no-same-owner -C /usr/local/cargo/bin cargo-llvm-cov \
 && tar -xzf /tools/cargo-audit.tgz --no-same-owner -C /usr/local/cargo/bin --strip-components=1 --wildcards '*/cargo-audit'
COPY . .
USER 10001:10001
ENV CARGO_HOME=/cargo CARGO_TARGET_DIR=/target CARGO_INCREMENTAL=0 \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-fuse-ld=lld"
