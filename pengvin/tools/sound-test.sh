#!/bin/bash
# Runs sound_tests.rs on a sound server of its own: no sound card, own folder, gone at the end.
set -u
cd "$(dirname "$0")/.."
T=$(mktemp -d); mkdir -p "$T/run" "$T/conf/wireplumber/wireplumber.conf.d" "$T/data"; chmod 700 "$T/run"
cat > "$T/conf/wireplumber/wireplumber.conf.d/a.conf" <<X
wireplumber.profiles = { main = { hardware.audio = disabled, hardware.bluetooth = disabled, hardware.video-capture = disabled } }
X
export XDG_RUNTIME_DIR="$T/run" XDG_CONFIG_HOME="$T/conf" XDG_STATE_HOME="$T/state" SOUND_FOLDER="$T/data" SOUND_TEST=1
unset PIPEWIRE_REMOTE PIPEWIRE_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS
cat > "$T/go.sh" <<'X'
pipewire >"$SOUND_FOLDER/pw.log" 2>&1 & P=$!
sleep 0.5
wireplumber >"$SOUND_FOLDER/wp.log" 2>&1 & W=$!
sleep 1
pw-cli create-node adapter '{ factory.name=support.null-audio-sink node.name=desk media.class=Audio/Sink object.linger=true audio.position=[FL FR] }' >/dev/null
sleep 0.5
timeout 60 cargo test --release the_capture_works -- --nocapture 2>&1 | grep -vE '^\s*(Finished|Running)'
kill $W $P
X
CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" dbus-run-session -- bash "$T/go.sh"
rm -rf "$T"
