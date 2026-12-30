#!/usr/bin/env bash
# What GitHub's runner needs before labyrinth-daily-check can run on it: QEMU, the use of KVM, and the program itself. It changes the
# computer's settings: only for a runner, which is thrown away afterwards.
set -euo pipefail
[ "${GITHUB_ACTIONS:-}" = true ] || { echo "only for GitHub's runners" >&2; exit 1; }
sudo apt-get update -qq
sudo apt-get install -y -qq --no-install-recommends qemu-system-x86 qemu-utils ovmf >/dev/null
# (the runner's account may not use /dev/kvm until a rule says so)
echo 'KERNEL=="kvm", GROUP="kvm", MODE="0666", OPTIONS+="static_node=kvm"' | sudo tee /etc/udev/rules.d/99-kvm.rules >/dev/null
sudo udevadm control --reload-rules
sudo udevadm trigger --name-match=kvm || true
sudo udevadm settle
# QEMU 10.2 can stand still while it waits through io_uring (its issue 4581)
sudo sysctl -q kernel.io_uring_disabled=2
cargo build --release --locked --manifest-path "$(dirname "$0")/../Cargo.toml"
