/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef SPOTIFY_RADIO_H
#define SPOTIFY_RADIO_H
#include <stdint.h>
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif
#define SR_ABI 2u
enum sr_flags {
    SR_VALID=1, SR_SELECTED=2, SR_POWERED=4, SR_PAUSED=8,
    SR_INTERIOR=16, SR_HEADPHONES=32, SR_PORTABLE=64,
    SR_DIALOGUE=128, SR_CINEMATIC=256, SR_FOCUSED=512, SR_WHEEL=1024
};
typedef struct sr_vec3 { float x,y,z; } sr_vec3;
typedef struct sr_state {
    uint32_t size, abi, flags, reserved;
    uint64_t timestamp_ns;
    sr_vec3 source, listener, camera, camera_right;
    float receiver_volume; /* 0..1, portable Low/Medium/Loud mapped by adapter */
    float radio_volume; /* 0..1, title's combined radio and master volume */
} sr_state;
/* Host-owned 48 kHz stereo f32 output. Callbacks must be thread-safe and remain
 * valid until destroy returns. write returns the number of accepted samples. */
typedef struct sr_output {
    void *context;
    size_t (*write)(void *, const float *, size_t);
    void (*flush)(void *);
    /* nonzero: no sound now (pause menu, radio off). Called for every block. */
    int32_t (*silent)(void *);
} sr_output;
typedef struct sr_personal_input {
    uint64_t now_ms, label_at, prompt_at;
    uint32_t flags, shortcut, station, prompt, volume, style_off;
} sr_personal_input;
#ifdef __cplusplus
}
#endif
#endif
