#!/usr/bin/env bash
set -euo pipefail
device=$(xcrun simctl list devices available -j | python -c "import json,sys;d=json.load(sys.stdin)['devices'];print(next(x['udid'] for k in sorted(d,reverse=True) if 'iOS' in k for x in d[k] if x['name'].startswith('iPhone')))")
xcrun simctl boot "$device" || true
xcrun simctl bootstatus "$device" -b
xcrun simctl keychain "$device" add-root-cert "$RUNNER_TEMP/mobile-qa/ca.crt"
cd apps/desktop
flutter pub get --enforce-lockfile
flutter build ios --simulator --debug --dart-define=NEXDESK_DEFAULT_DIRECTORY=https://localhost:54361
xcrun simctl install "$device" build/ios/iphonesimulator/Runner.app
cd ../..
export SIM_DEVICE_FOR_QA="$device"
d="$RUNNER_TEMP/mobile-qa"
iface=$(route -n get default | awk '/interface:/{print $2; exit}')
relay=$(ipconfig getifaddr "$iface")
python -c 'import ipaddress,sys; a=ipaddress.ip_address(sys.argv[1]);assert a.version==4 and a.is_private and not a.is_loopback' "$relay"
export NEXDESK_TURN_SECRET="$(openssl rand -hex 32)"
export NEXDESK_TURN_URLS='turn:127.0.0.1:3479?transport=udp turn:127.0.0.1:3479?transport=tcp'
export NEXDESK_ICE_RELAY_ONLY=1
umask 077
printf 'listening-ip=127.0.0.1\nlistening-port=3479\nrelay-ip=%s\nmin-port=51260\nmax-port=51269\nno-cli\nno-tls\nno-dtls\nno-multicast-peers\nuse-auth-secret\nstatic-auth-secret=%s\nrealm=local-nexdesk-test\ndenied-peer-ip=0.0.0.0-255.255.255.255\nallowed-peer-ip=%s\n' "$relay" "$NEXDESK_TURN_SECRET" "$relay" > "$d/turn.conf"
turnserver -c "$d/turn.conf" --pidfile="$d/turn.pid" --log-file=stdout >"$d/turn.log" 2>&1 &
turnpid=$!
trap 'kill "$turnpid" 2>/dev/null || true' EXIT
python -c 'import socket,time; end=time.monotonic()+15
while time.monotonic()<end:
 try:
  with socket.create_connection(("127.0.0.1",3479),.3): break
 except OSError: time.sleep(.25)
else: raise SystemExit("private test relay did not start")'
if python tools/profile/mobile.py ios target/release/nexdesk-agent target/release/nexdesk-signaling out/ios.json; then exit 0; fi
xcrun simctl terminate "$device" dev.nexdesk.nexdeskDesktop || true
sleep 2
mkdir -p out/ios-vp8
QA_MOBILE_CODEC=vp8 python tools/profile/mobile.py ios target/release/nexdesk-agent target/release/nexdesk-signaling out/ios-vp8/ios.json
