# docker build -f deploy/discord-bot/Dockerfile -t trv-discord .   (from the repository's root)
FROM rust:1-trixie AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN cargo build --release --locked -p libretrv-discord

FROM debian:trixie-slim
COPY --from=build /src/target/release/trv-discord /usr/local/bin/trv-discord
RUN install -d -o 10700 -g 10700 -m 0700 /state
USER 10700:10700
ENTRYPOINT ["/usr/local/bin/trv-discord", "/etc/trv-discord.yaml"]
