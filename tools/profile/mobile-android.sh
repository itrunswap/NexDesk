#!/usr/bin/env bash
set -euo pipefail
d="$RUNNER_TEMP/mobile-qa"
export PATH="$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$PATH"
mkdir -p "$HOME/.gradle/init.d"
cat > "$HOME/.gradle/init.d/qa-central.gradle" <<'GRADLE'
def addCentral = { repos ->
    repos.maven { name = "QaGoogleCentral"; url = uri("https://maven-central.storage-download.googleapis.com/maven2/") }
}
beforeSettings { s ->
    addCentral(s.pluginManagement.repositories)
    s.pluginManagement.repositories.google()
    s.pluginManagement.repositories.gradlePluginPortal()
    addCentral(s.dependencyResolutionManagement.repositories)
}
beforeProject { p ->
    addCentral(p.buildscript.repositories)
}
GRADLE
sed -i 's|mavenCentral()|maven { url = uri("https://maven-central.storage-download.googleapis.com/maven2/") }; mavenCentral()|' apps/desktop/android/build.gradle.kts
res=apps/desktop/android/app/src/main/res
mkdir -p "$res/raw" "$res/xml"
cp "$d/ca.crt" "$res/raw/qa_ca.crt"
echo '<network-security-config><domain-config cleartextTrafficPermitted="false"><domain includeSubdomains="false">localhost</domain><trust-anchors><certificates src="@raw/qa_ca"/></trust-anchors></domain-config></network-security-config>' > "$res/xml/nexdesk_network.xml"
export NEXDESK_ANDROID_SIGNING_PROPERTIES="$d/qa-signing.properties"
pass=$(openssl rand -hex 24)
keytool -genkeypair -keystore "$d/qa-local.p12" -storetype PKCS12 -keyalg RSA -keysize 2048 -alias local-test -validity 7 -storepass "$pass" -keypass "$pass" -dname 'CN=NexDesk Disposable Android Emulator Test' >/dev/null
printf 'storeFile=qa-local.p12\nstorePassword=%s\nkeyAlias=local-test\nkeyPassword=%s\n' "$pass" "$pass" > "$NEXDESK_ANDROID_SIGNING_PROPERTIES"
unset pass
cd apps/desktop
flutter pub get --enforce-lockfile
for i in 1 2 3; do
  if flutter build apk --release --target-platform android-x64 --dart-define=NEXDESK_DEFAULT_DIRECTORY=https://localhost:54361; then break; fi
  if test "$i" = 3; then exit 1; fi
  sleep 15
done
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
