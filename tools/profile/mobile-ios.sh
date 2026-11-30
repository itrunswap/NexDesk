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
SIM_DEVICE_FOR_QA="$device" python tools/profile/mobile.py ios target/release/nexdesk-agent target/release/nexdesk-signaling out/ios.json
