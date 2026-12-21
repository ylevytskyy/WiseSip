#!/usr/bin/env bash
# Checks that ANDROID_SERIAL names the phone we mean to test on, before anything is installed. Sourced by scripts/verify-android-device.sh.
#   ANDROID_SERIAL            required: the serial from "adb devices"
# The phone is fixed: ro.product.model must be "Redmi Note 7" and ro.product.device "lavender" (the Note 7 Pro is "violet").
# The environment cannot change that; if --probe shows other real values for our phone, change this file on purpose.
# android_device_require runs only reads (devices, getprop); every failure is a setup error: it prints "SETUP ERROR: ..." on
# stderr and exits 2. On success it prints the five values (model, device, Android release, API level, ABIs) and sets ADB (an
# array: adb -s <serial>), DEV_MODEL, DEV_DEVICE, DEV_RELEASE, DEV_SDK, DEV_ABIS.
# The adb used is $ANDROID_HOME/platform-tools/adb when that exists, else the one on PATH.

android_device_error() {
  echo "SETUP ERROR: $*" >&2
  exit 2
}

android_device_prop() { # <property>
  "${ADB[@]}" shell getprop "$1" 2>/dev/null | tr -d '\r' | sed -e 's/[[:space:]]*$//'
}

android_device_require() {
  local adb_bin=adb listing state
  [[ -n "${ANDROID_HOME:-}" && -x "$ANDROID_HOME/platform-tools/adb" ]] && adb_bin="$ANDROID_HOME/platform-tools/adb"
  command -v "$adb_bin" >/dev/null 2>&1 || android_device_error "no adb (set ANDROID_HOME or put adb on PATH)"
  [[ -n "${ANDROID_SERIAL:-}" ]] \
    || android_device_error "ANDROID_SERIAL is not set: give the phone's serial from adb devices (nothing is guessed, nothing was installed)"
  ADB=("$adb_bin" -s "$ANDROID_SERIAL")

  listing="$("$adb_bin" devices 2>/dev/null || true)"
  state="$(awk -v s="$ANDROID_SERIAL" 'NR > 1 && $1 == s { print $2 }' <<<"$listing")"
  case "$state" in
    device) ;;
    unauthorized) android_device_error "$ANDROID_SERIAL is unauthorized: unlock the phone and accept the RSA fingerprint prompt, then run again" ;;
    "") android_device_error "$ANDROID_SERIAL is not in adb devices (cable, USB debugging, Install via USB on MIUI)" ;;
    *) android_device_error "$ANDROID_SERIAL is '$state', not 'device' (adb devices)" ;;
  esac

  local want_model="Redmi Note 7" want_device="lavender"
  DEV_MODEL="$(android_device_prop ro.product.model)"
  DEV_DEVICE="$(android_device_prop ro.product.device)"
  DEV_RELEASE="$(android_device_prop ro.build.version.release)"
  DEV_SDK="$(android_device_prop ro.build.version.sdk)"
  DEV_ABIS="$(android_device_prop ro.product.cpu.abilist)"
  echo "device model:   $DEV_MODEL"
  echo "device name:    $DEV_DEVICE"
  echo "Android:        Android $DEV_RELEASE (API level $DEV_SDK)"
  echo "ABIs:           $DEV_ABIS"
  echo "serial:         $ANDROID_SERIAL"

  [[ "$DEV_MODEL" == "$want_model" ]] \
    || android_device_error "model is '$DEV_MODEL', expected '$want_model': this is not our phone; nothing was installed"
  [[ "$DEV_DEVICE" == "$want_device" ]] \
    || android_device_error "device is '$DEV_DEVICE', expected '$want_device': this is not our phone; nothing was installed"
  [[ "$DEV_SDK" =~ ^[0-9]+$ ]] || android_device_error "API level '$DEV_SDK' is not a number"
  (( DEV_SDK >= 26 )) || android_device_error "API level $DEV_SDK is below 26 (the sample's minSdk)"
  case ",$DEV_ABIS," in
    *,arm64-v8a,*) ;;
    *) android_device_error "ABIs '$DEV_ABIS' do not list arm64-v8a: the app would fail with INSTALL_FAILED_NO_MATCHING_ABIS" ;;
  esac
}

# The phone must be awake and unlocked: Android runs the app of a locked phone in the background, where its threads wake up to
# some 50 ms late, and the gate would judge that and not the app in use. Needs ADB (android_device_require). Only reads.
android_device_require_unlocked() {
  local policy
  policy="$("${ADB[@]}" shell dumpsys window policy 2>/dev/null | tr -d '\r' || true)"
  if grep -q 'interactiveState=INTERACTIVE_STATE_AWAKE' <<<"$policy" && grep -q 'mIsShowing=false' <<<"$policy"; then return 0; fi
  android_device_error "the screen of $ANDROID_SERIAL is off or locked (or its state cannot be read): unlock the phone, then run again"
}
