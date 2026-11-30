#!/usr/bin/env bash
set -euo pipefail
work=$(mktemp -d "$RUNNER_TEMP/nexdesk-qa.XXXXXX")
keychain="$work/qa.keychain-db"
previous=$(security default-keychain -d user | tr -d '"' | sed 's/^ *//')
cleanup() {
    security default-keychain -d user -s "$previous"
    security delete-keychain "$keychain"
}
trap cleanup EXIT
password=$(openssl rand -hex 24)
security create-keychain -p "$password" "$keychain"
security unlock-keychain -p "$password" "$keychain"
security default-keychain -d user -s "$keychain"
unset password
python tools/profile/collect.py "$@" --directory-exe target/release/nexdesk-signaling
