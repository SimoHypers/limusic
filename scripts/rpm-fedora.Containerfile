# Build host for the release rpm (scripts/rpm-fedora.sh). Fedora 44: glibc 2.43 and OpenSSL 3, the
# floor every rpm had while releases were cut on a Fedora machine. No node: the SPA is built on the
# host and handed in.
FROM registry.fedoraproject.org/fedora:44
RUN dnf -y install gcc gcc-c++ make pkgconf-pkg-config openssl-devel webkit2gtk4.1-devel \
      librsvg2-devel mpv-libs-devel libappindicator-gtk3-devel rpm curl perl \
    && dnf clean all
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable
ENV PATH=/root/.cargo/bin:$PATH
RUN cargo install tauri-cli --version "^2" --locked
