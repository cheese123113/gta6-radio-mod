// SPDX-License-Identifier: GPL-3.0-or-later
// The capture as plain functions for tap.rs. All are called by one thread.
#include "pipewire_audio.h"
#include <cstdio>
#include <cstring>
using radio::PipeWireAudio;
namespace {
void put(char *out, uint32_t size, const char *text) { if (out && size) std::snprintf(out,size,"%s",text); }
}
struct tap_stats { uint64_t captured, rendered, overruns; uint32_t ready, waiting; };
extern "C" uint64_t radio_now() { return radio::monotonicNs(); }
// Null: it could not start, and why is in `text`.
extern "C" void *tap_new(const char *folder, const char *app, const sr_output *output, char *text, uint32_t size) {
    try {
        radio::AudioConfig config; config.dataDir=folder; config.app=app;
        std::filesystem::create_directories(config.dataDir);
        return new PipeWireAudio(config,*output);
    } catch (const std::exception& e) { put(text,size,e.what()); }
      catch (...) { put(text,size,"unknown failure"); }
    return nullptr;
}
// One round of 20 ms. 0: the capture has failed and has to be made anew.
extern "C" int32_t tap_round(void *tap, const sr_state *state, float player, tap_stats *stats, char *text, uint32_t size) {
    try {
        auto& audio=*static_cast<PipeWireAudio*>(tap);
        audio.playerVolume(player);
        audio.update(radio::mixState(*state,radio::monotonicNs()));
        const auto s=audio.service();
        *stats={s.captured,s.rendered,s.overruns,s.ready,s.waiting};
        put(text,size,s.status.c_str());
        return 1;
    } catch (const std::exception& e) { put(text,size,e.what()); }
      catch (...) { put(text,size,"unknown failure"); }
    return 0;
}
// Gives the player its own output back first.
extern "C" void tap_free(void *tap) { delete static_cast<PipeWireAudio*>(tap); }
