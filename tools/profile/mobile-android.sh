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
if test -f android/gradlew; then (cd android && bash gradlew --stop); fi
cd ../..
timeout 20 adb wait-for-device
adb install apps/desktop/build/app/outputs/flutter-apk/app-release.apk
adb reverse tcp:54361 tcp:54361
if python tools/profile/mobile.py android target/release/nexdesk-agent target/release/nexdesk-signaling out/android.json; then exit 0; fi
timeout 8 adb shell am force-stop dev.nexdesk.nexdesk_desktop || true
relay=$(ip -o -4 addr show scope global | awk '{split($4,x,"/");print x[1];exit}')
python -c 'import ipaddress,sys; a=ipaddress.ip_address(sys.argv[1]);assert a.version==4 and a.is_private and not a.is_loopback' "$relay"
export NEXDESK_TURN_SECRET="$(openssl rand -hex 32)"
export NEXDESK_TURN_URLS='turn:127.0.0.1:3479?transport=tcp turn:10.0.2.2:3479?transport=udp'
export NEXDESK_ICE_RELAY_ONLY=1
umask 077
printf 'listening-ip=127.0.0.1\nlistening-port=3479\nrelay-ip=%s\nmin-port=51260\nmax-port=51269\nno-cli\nno-tls\nno-dtls\nno-multicast-peers\nuse-auth-secret\nstatic-auth-secret=%s\nrealm=local-nexdesk-test\ndenied-peer-ip=0.0.0.0-255.255.255.255\nallowed-peer-ip=%s\n' "$relay" "$NEXDESK_TURN_SECRET" "$relay" > "$d/turn.conf"
turnserver -c "$d/turn.conf" --pidfile="$d/turn.pid" --log-file=stdout >"$d/turn.log" 2>&1 &
turnpid=$!
trap 'kill "$turnpid" 2>/dev/null || true' EXIT
sleep 1; kill -0 "$turnpid"
timeout 8 adb reverse tcp:3479 tcp:3479
mkdir -p out/android-relay
python tools/profile/mobile.py android target/release/nexdesk-agent target/release/nexdesk-signaling out/android-relay/android.json
