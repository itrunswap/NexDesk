#!/usr/bin/env bash
set -euo pipefail
d="$RUNNER_TEMP/mobile-qa"
res=apps/desktop/android/app/src/main/res
mkdir -p "$res/raw" "$res/xml"
cp "$d/ca.crt" "$res/raw/qa_ca.crt"
echo '<network-security-config><domain-config><domain>localhost</domain><trust-anchors><certificates src="@raw/qa_ca"/></trust-anchors></domain-config></network-security-config>' > "$res/xml/qa_network.xml"
sed -i 's/<application/<application android:networkSecurityConfig="@xml\/qa_network"/' apps/desktop/android/app/src/main/AndroidManifest.xml
cd apps/desktop
flutter pub get --enforce-lockfile
flutter build apk --release --target-platform android-x64 --dart-define=NEXDESK_DEFAULT_DIRECTORY=https://localhost:54361
cd ../..
sdkmanager 'system-images;android-35;google_apis;x86_64' >/dev/null
printf 'no\n' | avdmanager create avd -n resources -k 'system-images;android-35;google_apis;x86_64' --force
sudo setfacl -m "u:$USER:rw" /dev/kvm
"$ANDROID_HOME/emulator/emulator" -avd resources -no-audio -no-window -no-boot-anim -no-snapshot -gpu swiftshader_indirect -memory 3072 >"$d/emulator.log" 2>&1 &
emu=$!
trap 'kill "$emu" 2>/dev/null || true' EXIT
adb wait-for-device
for i in {1..100}; do test "$(adb shell getprop sys.boot_completed | tr -d '\r')" = 1 && break; sleep 2; done
adb shell input keyevent 82
adb install apps/desktop/build/app/outputs/flutter-apk/app-release.apk
adb reverse tcp:54361 tcp:54361
python tools/profile/mobile.py android target/release/nexdesk-agent target/release/nexdesk-signaling out/android.json
