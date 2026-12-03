#!/usr/bin/env bash
# One-time dev environment setup. Safe to re-run.
set -euo pipefail

if ! command -v cargo >/dev/null; then
  echo "cargo not found: install Rust first (https://rustup.rs)" >&2
  exit 1
fi

rustup component add rustfmt clippy

if command -v just >/dev/null; then
  echo "just already installed: $(just --version)"
else
  cargo install just --locked
fi

if command -v cargo-deny >/dev/null; then
  echo "cargo-deny already installed: $(cargo deny --version)"
else
  cargo install cargo-deny --locked
fi

# sqlx's CLI: migrations and `just sqlx-prepare`. PostgreSQL only, rustls.
if command -v sqlx >/dev/null; then
  echo "sqlx-cli already installed: $(sqlx --version)"
else
  cargo install sqlx-cli --version 0.9.1 --locked --no-default-features --features postgres,rustls
fi

# The tests and the local database (`just db`) run PostgreSQL in Docker.
if ! command -v docker >/dev/null; then
  echo "docker not found: install Docker, the tests need it" >&2
fi

# Code coverage (`just coverage`).
rustup component add llvm-tools-preview
if command -v cargo-llvm-cov >/dev/null; then
  echo "cargo-llvm-cov already installed: $(cargo llvm-cov --version)"
else
  cargo install cargo-llvm-cov --locked
fi

echo "Done. Run 'just' for the quick checks, 'just full-check' before committing."
