#!/usr/bin/env bash
# Prints the UDID of an available iPhone simulator and boots it (a no-op when it is booted).
# The booted iPhone comes first, else the one of the newest iOS runtime (the latest one used among equals).
# Usage: scripts/ios-simulator.sh
set -euo pipefail

json="$(xcrun simctl list devices available -j)"
udid="$(printf '%s' "$json" | /usr/bin/python3 -I -c '
import json, re, sys
def version(runtime):
    m = re.search(r"iOS-(\d+(?:-\d+)*)$", runtime)
    return tuple(int(p) for p in m.group(1).split("-")) if m else None
best = None
for runtime, devices in json.load(sys.stdin)["devices"].items():
    v = version(runtime)
    if v is None:
        continue
    for d in devices:
        if not d.get("isAvailable") or "iPhone" not in d["deviceTypeIdentifier"]:
            continue
        key = (d["state"] == "Booted", v, d.get("lastUsedAt", ""))
        if best is None or key > best[0]:
            best = (key, d["udid"])
print(best[1] if best else "")
')"
[[ -n "$udid" ]] || { echo "ios-simulator: no available iPhone simulator" >&2; exit 1; }
xcrun simctl bootstatus "$udid" -b >/dev/null 2>&1 || { echo "ios-simulator: $udid did not boot" >&2; exit 1; }
echo "$udid"
