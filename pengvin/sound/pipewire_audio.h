// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include "mix.h"
#include <memory>
#include <atomic>
#include <string>
#include <filesystem>
#include "SpatialParameters.h"
namespace radio {
struct AudioConfig {
    spotify_radio::SpatialParameters spatial;
    std::filesystem::path dataDir;
    std::string app; // the player's name in the mixer, lower case
    // Only the game's slider controls cabin/headphone gain. Keep the relative
    // exterior attenuation, without the former private radio-volume multiplier.
    AudioConfig() {
        spatial.interior=1.f; spatial.exterior=.55f/.65f;
        // Normalize the full-level capture to the native stations' measured
        // programme level before applying the game slider and spatial effects.
        spatial.targetRms=.05f; spatial.minNormalizationGain=.1f;
    }
};
struct AudioStats {
    uint64_t captured{}, rendered{}, underruns{}, overruns{};
    uint32_t routed{};
    bool ready{}, waiting{}; // heard through the game; no stream of the player there yet
    std::string status;
};
// All public methods called by the desktop worker only. PipeWire callbacks own
// graph state under its thread-loop lock; realtime processing never takes it.
class PipeWireAudio {
    struct Impl;
    std::unique_ptr<Impl> impl_;
public:
    explicit PipeWireAudio(const AudioConfig&, sr_output);
    ~PipeWireAudio();
    PipeWireAudio(const PipeWireAudio&) = delete;
    void update(MixState);
    AudioStats service();
    /// The player turns its own sound down by this much (1: not at all) before it can be captured.
    void playerVolume(float factor);
};
}
