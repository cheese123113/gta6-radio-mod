// SPDX-License-Identifier: GPL-3.0-or-later
// From PengVIn's Spotify Radio (Dot), backend/controller.h: what the game's state means for the sound.
#pragma once
#include <ctime>
#include "spotify_radio.h"
#include "SpatialMix.h"
namespace radio {
inline uint64_t monotonicNs() noexcept {
    timespec ts{}; clock_gettime(CLOCK_MONOTONIC, &ts);
    return uint64_t(ts.tv_sec)*1000000000ull + uint64_t(ts.tv_nsec);
}
struct MixState {
    uint64_t time{};
    spotify_radio::StereoGain gain{};
    int32_t mode{};
    bool hardMute{true};
    uint64_t lifetime{400000000};
    float volume{1};
};
inline bool fresh(const sr_state& state, uint64_t now) {
    const uint64_t ttl = state.flags & (SR_INTERIOR | SR_HEADPHONES) ? 2500000000ull : 400000000ull;
    return (state.flags & SR_VALID) && state.timestamp_ns <= now && now-state.timestamp_ns <= ttl;
}
inline MixState mixState(const sr_state& s, uint64_t now) {
    MixState m; m.time = s.timestamp_ns; m.volume = s.radio_volume;
    const auto f = s.flags;
    m.lifetime = f & (SR_INTERIOR | SR_HEADPHONES) ? 2500000000ull : 400000000ull;
    m.hardMute = !fresh(s, now) || !(f & SR_POWERED) || (f & SR_PAUSED) || s.radio_volume == 0;
    m.mode = ((f & (SR_INTERIOR | SR_HEADPHONES)) ? 1 : 0) | ((f & SR_DIALOGUE) ? 2 : 0) | ((f & SR_CINEMATIC) ? 4 : 0);
    if (m.hardMute || !(f & SR_SELECTED)) return m;
    const auto pos = [](sr_vec3 p) { return spotify_radio::Position{p.x,p.y,p.z}; };
    m.gain = spotify_radio::spatialGain(pos(s.source), pos(s.listener), pos(s.camera), pos(s.camera_right),
        f & (SR_INTERIOR | SR_HEADPHONES), true, 35.f);
    m.gain.left *= s.receiver_volume; m.gain.right *= s.receiver_volume;
    return m;
}
}
