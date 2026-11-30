#!/usr/bin/env bash
set -euo pipefail
export PATH="$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$PATH"
d="$RUNNER_TEMP/mobile-qa"
export ANDROID_AVD_HOME="$d/avd-index"
mkdir -p "$ANDROID_AVD_HOME"
df -h "$RUNNER_TEMP"
sdkmanager 'system-images;android-35;google_apis;x86_64' >/dev/null
printf 'no\n' | avdmanager create avd -n resources --path "$d/resources.avd" -k 'system-images;android-35;google_apis;x86_64' --force
sudo setfacl -m "u:$USER:rw" /dev/kvm
emulator="$ANDROID_HOME/emulator/emulator"
printf 'avd.ini.encoding=UTF-8\npath=%s\ntarget=android-35\n' "$d/resources.avd" > "$ANDROID_AVD_HOME/resources.ini"
"$emulator" -list-avds | grep -Fx resources
"$emulator" -accel-check
config="$d/resources.avd/config.ini"
sed -i '/^disk.dataPartition.size=/d' "$config"
printf '\ndisk.dataPartition.size=2048M\n' >> "$config"
adb start-server
nohup "$emulator" -avd resources -no-audio -no-window -no-boot-anim -no-snapshot -gpu software -memory 2048 -cores 2 -partition-size 2048 >"$d/emulator.log" 2>&1 </dev/null &
emupid=$!
for i in {1..100}; do
  if ! kill -0 "$emupid" 2>/dev/null; then tail -80 "$d/emulator.log"; exit 1; fi
  if [[ $(adb devices | awk '$2=="device" {print $1; exit}') == emulator-* ]]; then
    boot=$(timeout 6 adb shell getprop sys.boot_completed 2>/dev/null | tr -d '\r' || true)
    if [[ $boot == 1 ]]; then adb shell input keyevent 82; exit 0; fi
  fi
  sleep 3
done
tail -80 "$d/emulator.log"
exit 1
