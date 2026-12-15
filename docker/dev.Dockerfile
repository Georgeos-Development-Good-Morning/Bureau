# The Linux side of Bureau's checks in one image: the firmware host tests, the UI simulator and
# its render sweep, and the Rust companion's fmt/clippy/test on Linux. Ubuntu 24.04 like CI's
# Linux runners (Blacksmith ubuntu-2404), so renders and sanitizer reports match CI's.
# The firmware itself is built in Espressif's image instead (scripts/docker.sh firmware).
#
# Built by scripts/docker.sh (docker build -f docker/dev.Dockerfile docker/), which passes the
# toolchain named in companion-rs/rust-toolchain.toml. Nothing of the repository is copied in:
# it is mounted at /src when a container runs, and copied into the /work volume to build there.
FROM ubuntu@sha256:168a88cc61bdd95c8f871e3903d4e0a525e340c2b28a70dadd6d1503ecc7c391

ARG RUST_TOOLCHAIN
RUN test -n "$RUST_TOOLCHAIN" || { echo "build with --build-arg RUST_TOOLCHAIN=<rust-toolchain.toml's channel>" >&2; exit 1; }

# gcc/binutils (ld -b binary for the simulator's fonts), cmake (Mbed TLS for the host tests),
# git (they clone cJSON, Mbed TLS and LVGL at pinned tags), rsync (scripts/docker.sh copies the
# tree into a volume and the outputs back), curl for rustup-init, the aarch64
# linker for CI's Raspberry Pi build; jinja2 and jsonschema for Mbed TLS's generated sources.
RUN apt-get update -qq \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
      build-essential cmake git ca-certificates curl pkg-config python3 python3-jinja2 python3-jsonschema rsync gcc-aarch64-linux-gnu \
 && rm -rf /var/lib/apt/lists/*

# Rust where every user can read it; the registry and git caches are volumes (scripts/docker.sh)
# made writable for any uid, so a container run as the caller's uid on Linux can fill them.
# rustup-init is one pinned version, checked against its sha256 here, then run (no curl | sh). To
# change it: the version from static.rust-lang.org/rustup/release-stable.toml, the sha256 from
# static.rust-lang.org/rustup/archive/<version>/x86_64-unknown-linux-gnu/rustup-init.sha256.
ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo
ENV PATH=/usr/local/cargo/bin:$PATH
RUN cd /tmp \
 && version=1.29.3 sha256=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55 \
 && curl -fsSLO "https://static.rust-lang.org/rustup/archive/$version/x86_64-unknown-linux-gnu/rustup-init" \
 && echo "$sha256  rustup-init" | sha256sum -c - \
 && chmod +x rustup-init \
 && ./rustup-init -y -q --no-modify-path --profile minimal --default-toolchain "$RUST_TOOLCHAIN" -c rustfmt,clippy \
 && rm rustup-init \
 && rustup target add aarch64-unknown-linux-gnu --toolchain "$RUST_TOOLCHAIN" \
 && mkdir -p /usr/local/cargo/registry /usr/local/cargo/git /cache/target /work \
 && chmod -R a+rX /usr/local/rustup /usr/local/cargo \
 && chmod 1777 /usr/local/cargo/registry /usr/local/cargo/git /cache/target /work

# The repository is mounted from the host, owned by another uid: let git read it (the scripts run
# git -C on the clones they keep under build/).
RUN git config --system --add safe.directory '*'

# Cargo's output stays out of the mounted tree: companion-rs/target belongs to the host's cargo
# (another path, so every build would start over), and a volume is much faster than a Windows mount.
ENV CARGO_TARGET_DIR=/cache/target
WORKDIR /work
