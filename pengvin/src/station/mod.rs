// SPDX-License-Identifier: GPL-3.0-or-later
// Spotify as a real station of the game's radio (build 1.0.2.1). The game's own silent station is the pattern:
// a second one is built from it by the game's own code and put at the end of the dial. The game then does the
// rest: tuning, the wheel, the car's on/off switch, headphones. The sound comes from sound.rs.
//
// This and the files beside it are from PengVIn's Spotify Radio by Dot (ported from RadioTrial.cpp,
// VehiclePosition.h and PauseSignal.h there), on today's mod interface. New here: `tune`.

pub mod label;
pub mod tile;
pub mod words;

use crate::phone::link::Radio;
use crate::{call, log, native, read_bytes};
use crate::sound::{self, CINEMATIC, DIALOGUE, FOCUSED, HEADPHONES, INTERIOR, PAUSED, POWERED, SELECTED, State, VALID, Vec3, WHEEL};
use std::ffi::c_void;
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// 0: the hooks do nothing.
pub static HOOK_GATE: AtomicU64 = AtomicU64::new(0);
/// Held while a hook runs; shutdown waits for it.
pub static LIFETIME: RwLock<()> = RwLock::new(());
pub const WKTT_KEY: u32 = 0x8aa1_5692;
/// The station's name hash, for the game and for the menu.
pub const STATION_KEY: u32 = 0x5350_4f54;
const STOCK_COUNT: usize = 141;
const MIN_UNLOCKED: usize = 22;
const MAX_STATIONS: usize = 255;
const MAX_ALLOCATIONS: u8 = 8;
const MANAGER: usize = 0xab5_cdf8;
const AUDIO_LOCK: usize = 0xaad_44e0;

const INDEX: u64 = 0x3F95_236C_1750_883B;
const NAME: u64 = 0xFB93_5746_4D71_35EA;
const PED: u64 = 0x6471_F11F_F69D_8A77;
const VEHICLE: u64 = 0xE5D1_5782_9F6B_52FE;
const RETUNING: u64 = 0xB5DE_B19A_5EAE_58C6;
const LOCAL_ON: u64 = 0x5B3F_2FC4_B516_FABC;
/// The other script commands used, by name.
const NAMES: [&str; 6] = [
    "PED::IS_PED_SITTING_IN_ANY_VEHICLE",
    "ENTITY::DOES_ENTITY_EXIST",
    "ENTITY::GET_ENTITY_COORDS",
    "PED::IS_PED_ON_FOOT",
    "AUDIO::_IS_ANY_SPEECH_OR_CONVERSATION_PLAYING",
    "CAMERA::IS_CINEMATIC_CAM_RENDERING",
];
const SEATED: usize = 0;
const EXISTS: usize = 1;
const COORDS: usize = 2;
const ON_FOOT: usize = 3;
const SPEECH: usize = 4;
const CINEMA: usize = 5;

pub fn base() -> usize {
    crate::game_base() as usize
}

/// The game's memory and code; every read is guarded.
pub struct Game;

impl Game {
    pub fn bytes(&self, at: usize, out: &mut [u8]) -> Option<()> {
        crate::host()?.memory().read(at, out).then_some(())
    }
    fn array<const N: usize>(&self, at: usize) -> Option<[u8; N]> {
        let mut b = [0; N];
        self.bytes(at, &mut b)?;
        Some(b)
    }
    pub fn u8(&self, a: usize) -> Option<u8> {
        self.array::<1>(a).map(|b| b[0])
    }
    pub fn u16(&self, a: usize) -> Option<u16> {
        self.array(a).map(u16::from_le_bytes)
    }
    pub fn u32(&self, a: usize) -> Option<u32> {
        self.array(a).map(u32::from_le_bytes)
    }
    pub fn u64(&self, a: usize) -> Option<u64> {
        self.array(a).map(u64::from_le_bytes)
    }
    pub fn ptr(&self, a: usize) -> Option<usize> {
        self.u64(a).map(|v| v as usize).filter(|v| *v != 0)
    }
    pub fn matches(&self, rva: usize, expected: &[u8]) -> bool {
        read_bytes((base() + rva) as u64, expected.len()).is_some_and(|b| b == expected)
    }
    pub fn call(&self, rva: usize, args: &[u64]) -> Option<u64> {
        call(rva as u64, args)
    }
    fn native(&self, id: u64, args: &[u64]) -> Option<[u64; 4]> {
        native(id, args)
    }
    fn write(&self, at: usize, bytes: &[u8]) -> Option<()> {
        // SAFETY: only the station table and its two counts, checked by `register` and `restore`.
        crate::host().is_some_and(|h| unsafe { h.memory().write(at, bytes) }).then_some(())
    }
    fn lock(&self) -> Option<RadioLock<'_>> {
        self.call(0x4b40, &[(base() + AUDIO_LOCK) as u64])?;
        Some(RadioLock(self))
    }
    fn truth(&self, id: u64, args: &[u64]) -> Option<bool> {
        self.native(id, args).map(|r| r[0] & 0xff != 0)
    }
    pub fn radio_volume(&self) -> Option<f32> {
        let radio = self.u32(base() + 0x9f15e98)?;
        let master = self.u32(base() + 0x9f15eac)?;
        if radio > 10 || master > 10 {
            return None;
        }
        Some((radio as f32 * 0.01) * master as f32)
    }
    // Guarded reads only: also used by the pause monitor when script ticks stop.
    pub fn paused(&self) -> Option<bool> {
        let manager = self.ptr(base() + 0x999abd8)?;
        let table = self.ptr(manager + 0x20)?;
        let count = self.u16(manager + 0x28)? as usize;
        if count == 0 || count > 1024 {
            return None;
        }
        let mut paused = false;
        for key in [0x8646b488, 0x01c46ad2] {
            let (mut first, mut end) = (0, count);
            while first < end {
                let mid = first + (end - first) / 2;
                if self.u32(table + mid * 16)? < key {
                    first = mid + 1
                } else {
                    end = mid
                }
            }
            if first == count || self.u32(table + first * 16)? != key {
                continue;
            }
            let app = self.ptr(table + first * 16 + 8)?;
            let vtable = self.ptr(app)?;
            if self.ptr(vtable + 0x28)? != base() + 0x4df8430 {
                return None;
            }
            paused |= self.u8(app + 0x3a)? >= 2;
        }
        if self.ptr(manager + 0x20)? != table || self.u16(manager + 0x28)? as usize != count {
            return None;
        }
        Some(paused)
    }
}

struct RadioLock<'a>(&'a Game);
impl Drop for RadioLock<'_> {
    fn drop(&mut self) {
        self.0.call(0x4d9_dab0, &[(base() + AUDIO_LOCK) as u64]);
    }
}

unsafe extern "C" {
    fn sr_personal_create() -> *mut c_void;
    fn sr_personal_destroy(p: *mut c_void);
    fn sr_personal_step(p: *mut c_void, input: *const PersonalInput, state: *mut State);
}

#[repr(C)]
#[derive(Default)]
struct PersonalInput {
    now_ms: u64,
    label_at: u64,
    prompt_at: u64,
    flags: u32,
    shortcut: u32,
    station: u32,
    prompt: u32,
    volume: u32,
    style_off: u32,
}

/// Headphones and the portable radio on foot (PersonalRadio.h, from SardineCat's LARP-SpotifyRadio).
struct Personal(usize);
impl Personal {
    fn new() -> Option<Personal> {
        // SAFETY: a plain allocation, freed by Drop.
        let p = unsafe { sr_personal_create() } as usize;
        (p != 0).then_some(Personal(p))
    }
    fn step(&mut self, input: &PersonalInput, state: &mut State) {
        // SAFETY: made by `new`; both pointers live through the call.
        unsafe { sr_personal_step(self.0 as *mut _, input, state) }
    }
}
impl Drop for Personal {
    fn drop(&mut self) {
        // SAFETY: made by `new`, freed once.
        unsafe { sr_personal_destroy(self.0 as *mut _) }
    }
}

#[derive(Default)]
struct Vehicle {
    selected: bool,
}

impl Vehicle {
    fn apply(&mut self, state: &mut State, seated: bool, ours: bool, powered: bool) {
        state.flags &= !(INTERIOR | POWERED);
        if seated {
            self.selected = ours;
            state.flags |= INTERIOR;
            if ours && powered {
                state.flags |= POWERED;
            }
        }
        // the stopped car's radio stays chosen on foot, so its pause is always seen
        if self.selected {
            state.flags |= SELECTED;
        }
    }
}

/// They play whatever the car or the on-foot rules say.
fn by_headphones(flags: u32) -> u32 {
    flags & !INTERIOR | SELECTED | POWERED | HEADPHONES
}

/// Every private function and field used is checked against the game before anything is changed.
pub const SIGNATURES: &[(usize, &[u8])] = &[
    // Native radio category, applied slider storage and scaling.
    (
        0x53a58c0,
        &[
            0x89, 0xc8, 0x48, 0x8d, 0x15, 0xcb, 0x05, 0xb7, 0x04, 0x8b, 0x04, 0x82, 0xc4, 0xe1,
            0xfa, 0x2a, 0xc0, 0xc5, 0xfa, 0x59, 0x05, 0x07, 0x61, 0xdb, 0x00, 0x8b, 0x05, 0xcd,
            0x05, 0xb7, 0x04, 0xc4, 0xe1, 0xf2, 0x2a, 0xc8, 0xc5, 0xfa, 0x59, 0xc1, 0xc3,
        ],
    ),
    (0x615b9e0, &[0x0b, 0xd7, 0x23, 0x3c]),
    (
        0x57f9a25,
        &[
            0x8b, 0x42, 0x34, 0x48, 0x89, 0xd6, 0x89, 0x05, 0x63, 0xc4, 0x71, 0x04, 0xc4, 0xe3,
            0x79, 0x04, 0x42, 0x38, 0x27, 0xc5, 0xf8, 0x11, 0x05, 0x58, 0xc4, 0x71, 0x04, 0x8b,
            0x42, 0x30, 0x89, 0x05, 0x63, 0xc4, 0x71, 0x04,
        ],
    ),
    (
        0x317c8e,
        &[0xb9, 0x01, 0x00, 0x00, 0x00, 0xe8, 0x28, 0xdc, 0x08, 0x05],
    ),
    (
        0x4c08390,
        &[
            0x48, 0x8b, 0x05, 0x61, 0x4a, 0xf5, 0x05, 0x8b, 0x80, 0x64, 0x09, 0, 0, 0xc3,
        ],
    ),
    (
        0x5335960,
        &[
            0x39, 0x91, 0x40, 0x08, 0, 0, 0x76, 0x08, 0x89, 0xd0, 0x48, 0x8b, 0x44, 0xc1, 0x40,
            0xc3, 0x31, 0xc0, 0xc3,
        ],
    ),
    (
        0x4f97130,
        &[0xba, 0x10, 0, 0, 0, 0xe9, 0x36, 0x50, 0xe0, 0xff],
    ),
    (
        0x1984410,
        &[
            0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x38, 0xc5, 0xf8, 0x29, 0x74, 0x24,
            0x20, 0x48, 0x89, 0xd7, 0x48, 0x89, 0xce, 0xe8,
        ],
    ),
    (
        0x242ecb0,
        &[
            0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x80, 0,
            0, 0, 0xc5, 0xf9, 0x7f, 0x7c, 0x24, 0x70, 0xc5,
        ],
    ),
    (
        0x19843c9,
        &[
            0x48, 0x63, 0x87, 0x40, 0x08, 0, 0, 0x8d, 0x48, 0x01, 0x89, 0x8f, 0x40, 0x08, 0, 0,
            0x4c, 0x89, 0x64, 0xc7, 0x40,
        ],
    ),
    (
        0x4b40,
        &[
            0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x8b, 0x69,
            0x1c, 0x48,
        ],
    ),
    (
        0x4d9dab0,
        &[
            0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75, 0x2a, 0x49, 0xb8, 0, 0, 0, 0, 0xff, 0xff,
        ],
    ),
    (
        0x350170,
        &[0x56, 0x48, 0x83, 0xec, 0x20, 0xe8, 0x56, 0x71, 0x0e, 0x00],
    ),
    (
        0x1be5130,
        &[
            0x0f, 0xb6, 0x41, 0x30, 0x49, 0x89, 0xc8, 0x83, 0xf8, 0x02, 0x75, 0x08,
        ],
    ),
    (0x4c083d2, &[0x8a, 0x80, 0xd7, 0x03, 0, 0]),
    (
        0x4c087fe,
        &[0x48, 0x8b, 0x80, 0xc0, 0x01, 0, 0, 0x48, 0x85, 0xc0],
    ),
    (
        0x55580,
        &[0xe8, 0x6b, 0xe0, 0x0c, 0x05, 0x84, 0xc0, 0x74, 0x38],
    ),
    (
        0x51235f0,
        &[
            0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x85, 0xc9, 0x74, 0x3f,
        ],
    ),
    (
        0x5123651,
        &[
            0x8b, 0x80, 0x00, 0x02, 0x00, 0x00, 0x85, 0xc0, 0x0f, 0x45, 0xf8,
        ],
    ),
    (
        0x520bd90,
        &[
            0xc5, 0xf9, 0x6f, 0x15, 0xd8, 0x11, 0xe2, 0x04, 0xc5, 0xfc, 0x10, 0x05, 0xb0, 0x11,
            0xe2, 0x04, 0xc5, 0xfc, 0x10, 0x1d, 0x98, 0x11, 0xe2, 0x04,
        ],
    ),
    (
        0x6e640,
        &[0x56, 0x66, 0x85, 0xd2, 0x74, 0x57, 0x0f, 0xb7, 0xd2],
    ),
    (0x4ec8b50, &[0x48, 0x8b, 0x05, 0x81, 0x20, 0xad, 0x04, 0xc3]),
    (0x4df8430, &[0x48, 0x8d, 0x41, 0x18, 0xc3]),
    (
        0x119a790,
        &[
            0x0f, 0xb7, 0x50, 0x28, 0x48, 0x8b, 0x48, 0x20, 0x41, 0xb8, 0x88, 0xb4, 0x46, 0x86,
        ],
    ),
    (
        0x119a7b6,
        &[
            0x0f, 0xb7, 0x50, 0x28, 0x48, 0x8b, 0x48, 0x20, 0x41, 0xb8, 0xd2, 0x6a, 0xc4, 0x01,
        ],
    ),
    (
        0x12ac20,
        &[
            0x48, 0x8b, 0x05, 0xb1, 0xff, 0x86, 0x09, 0x0f, 0xb7, 0x50, 0x28, 0x41, 0xb8, 0x9c,
            0x0e, 0x79, 0x2c, 0x48, 0x8b, 0x48, 0x20, 0xe9, 0x76, 0xdb, 0xfb, 0xff,
        ],
    ),
    (
        0xe87b0,
        &[0x56, 0x66, 0x85, 0xd2, 0x74, 0x57, 0x0f, 0xb7, 0xd2],
    ),
    (0x5229600, &[0x80, 0xf9, 0x02, 0x0f, 0x94, 0xc0, 0xc3]),
    // tuning: the player's receiver, whose request it is, the request itself, and finding a station
    // (not its first 11 bytes: the Keep Headphones mod, loaded first, hooks them)
    (RECEIVER + 11, &[0x8b, 0x89, 0xa0, 0x0f, 0, 0, 0x48, 0x8b, 0x96, 0xa8, 0x0f, 0, 0, 0xe8, 0x33, 0, 0, 0, 0x48, 0x85, 0xc0]),
    (OWN_RECEIVER, &[0x4c, 0x8b, 0x05, 0x31, 0x30, 0x51, 0x0a, 0xe9, 0x84, 0xe8, 0xd0, 0x04]),
    (WHO_ASKS, &[0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xce, 0x83, 0xfa, 0x03, 0x74]),
    (SWITCH_ON, &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x68, 0x4c, 0x8d, 0x74, 0x24, 0x28, 0x48, 0x89, 0xce, 0x44, 0x89, 0xc3]),
    (WORN, &[0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0x35, 0x3c, 0x96, 0x77, 0x06, 0x48, 0x85, 0xf6, 0x74, 0x2b, 0x8b, 0x8e, 0x9c]),
    (REQUEST, &[0x48, 0x83, 0xec, 0x38, 0x4c, 0x8b, 0x4a, 0x10, 0x48, 0x8d, 0x44, 0x24, 0x20, 0x48, 0x81, 0xc1, 0x90, 0x02, 0, 0]),
];


const FIND_STATION: usize = 0x9c_9040; // (radio manager, station hash) -> station or null
const RECEIVER: usize = 0x64_3db0; // (radio manager, make it) -> the radio the player hears, or null
const OWN_RECEIVER: usize = 0x64_3e00; // (size of the table, table) -> the player's headphones' radio, or null
const SWITCH_ON: usize = 0x245_c5b0; // (receiver, the script asking, forced)
const WORN: usize = 0x43d_d7f0; // () -> the player has headphones or earbuds on
const WHO_ASKS: usize = 0x197_70a0; // (&out, 8, forced): the script asking
const REQUEST: usize = 0x173_bd90; // (receiver, &request, clear the others)

pub struct Station {
    natives: [u64; 6],
    vehicle: Vehicle,
    /// 0 until it is on the dial
    pub station: usize,
    allocations: u8,
    manager: usize,
    personal: Personal,
}

pub(crate) fn unlocked_count(s: &Game) -> Option<u32> {
    let manager = s.ptr(base() + MANAGER)?;
    let total = s.u32(manager + 0x840)?;
    let count = s.u32(manager + 0x964)?;
    ((STOCK_COUNT as u32 + 1..=MAX_STATIONS as u32).contains(&total) && (MIN_UNLOCKED as u32 + 1..=total).contains(&count)).then_some(count)
}

impl Station {
    /// Looks at the game code and asks for the hooks. Only while the mod is being loaded.
    pub fn stage(hooks: &pengvin_mod::hooks::Hooks) -> Result<(), &'static str> {
        let g = &Game;
        if SIGNATURES.iter().any(|(at, code)| !g.matches(*at, code)) || !words::validate(g) || !label::validate(g) {
            return Err("the game's radio code looks different");
        }
        if !words::stage(hooks) || !label::stage(hooks) {
            return Err("the radio wheel could not be hooked");
        }
        Ok(())
    }

    /// Once the game's script commands are there.
    pub fn new() -> Result<Station, String> {
        let mut natives = [0; 6];
        for (slot, name) in natives.iter_mut().zip(NAMES) {
            *slot = crate::host().and_then(|h| h.natives().resolve(name)).ok_or_else(|| format!("missing script command {name}"))?;
        }
        let personal = Personal::new().ok_or("out of memory")?;
        Ok(Station { natives, vehicle: Vehicle::default(), station: 0, allocations: 0, manager: 0, personal })
    }

    /// Makes sure the station is on the dial. Ok(false): not now (loading).
    pub fn register(&mut self) -> Result<bool, &'static str> {
        let s = &Game;
        // All membership decisions use a locked live registry, including the
        // already-registered path: save loading can reorder or replace it.
        let _lock = s.lock().ok_or("radio lock unavailable")?;
        let Some(manager) = s.ptr(base() + MANAGER) else {
            HOOK_GATE.store(0, Ordering::Release);
            return Ok(false);
        };
        let Some(total) = s.u32(manager + 0x840) else {
            HOOK_GATE.store(0, Ordering::Release);
            return Ok(false);
        };
        let Some(unlocked) = s.u32(manager + 0x964) else {
            HOOK_GATE.store(0, Ordering::Release);
            return Ok(false);
        };
        if total == 0 || unlocked < MIN_UNLOCKED as u32 {
            HOOK_GATE.store(0, Ordering::Release);
            return Ok(false);
        }
        let total = total as usize;
        let unlocked = unlocked as usize;
        if unlocked > total || total < STOCK_COUNT {
            return Err("unsupported registry counts");
        }
        if total > MAX_STATIONS {
            return Err("radio station table full");
        }
        if self.station != 0 {
            let mut current = vec![0; total * 8];
            s.bytes(manager + 0x40, &mut current)
                .ok_or("unreadable station table")?;
            let mut slots = current.chunks_exact(8).enumerate().filter_map(|(i, p)| {
                (u64::from_le_bytes(p.try_into().unwrap()) == self.station as u64).then_some(i)
            });
            if let Some(slot) = slots.next() {
                if slot >= unlocked || slots.next().is_some() {
                    return Err("radio registry changed");
                }
                self.manager = manager;
                HOOK_GATE.store(1, Ordering::Release);
                return Ok(true);
            }
        }
        HOOK_GATE.store(0, Ordering::Release);
        if total == MAX_STATIONS {
            return Err("radio station table full");
        }
        // Existing unlocked indices stay unchanged; hidden receivers shift.
        let index = s.native(INDEX, &[]).ok_or("radio index unavailable")?[0];
        if index >= unlocked as u64 && index != 255 {
            return Ok(false);
        }
        let mut descriptor = None;
        let mut original = vec![0; (total + 1) * 8];
        s.bytes(manager + 0x40, &mut original)
            .ok_or("unreadable station table")?;
        let mut order = 0u32;
        let mut plain = 0;
        let mut wktt = 0;
        for i in 0..total {
            let station = s.ptr(manager + 0x40 + i * 8).ok_or("unreadable station")?;
            let data = s.ptr(station + 0x360).ok_or("unreadable descriptor")?;
            let key = s.u32(data + 8).ok_or("unreadable station key")?;
            let flags = s.u32(data + 1).ok_or("unreadable flags")?;
            if key == STATION_KEY && station != self.station {
                return Err("another mod has put Spotify on the radio already");
            }
            if s.u8(data) != Some(0x10) || station == self.station {
                return Err("unsupported registry identity");
            }
            if key == WKTT_KEY {
                wktt += 1;
                if i >= unlocked || s.u32(data + 12) != Some(22000) {
                    return Err("unsupported station order");
                }
            }
            if i < unlocked {
                plain += usize::from(flags & 0x3c == 0);
                order = order.max(s.u32(data + 12).ok_or("unreadable station order")?);
            }
            if key == 0xc774fde1 && s.u32(data + 0x3c) == Some(0) {
                let mut d = Box::new([0; 80]);
                s.bytes(data, &mut *d).ok_or("unreadable template")?;
                d[1..5].copy_from_slice(&(flags & !0x3c).to_le_bytes());
                d[8..12].copy_from_slice(&STATION_KEY.to_le_bytes());
                descriptor = Some(d);
            }
        }
        if wktt != 1 || plain < MIN_UNLOCKED {
            return Err("unsupported registry identity");
        }
        if self.allocations >= MAX_ALLOCATIONS {
            return Err("station allocation limit reached (8 per session)");
        }
        let mut d = descriptor.ok_or("silent station template missing")?;
        d[12..16].copy_from_slice(
            &order
                .checked_add(1000)
                .ok_or("station order overflow")?
                .to_le_bytes(),
        );
        self.allocations += 1;
        let station = s
            .call(0x4f97130, &[0x660])
            .filter(|v| *v != 0)
            .ok_or("station allocation failed")? as usize;
        // The title constructor retains the descriptor even on a later fault. Pin it now.
        let d = Box::leak(d);
        s.call(0x1984410, &[station as u64, d.as_ptr() as u64])
            .ok_or("station construction fault")?;
        s.call(0x242ecb0, &[station as u64])
            .ok_or("station initialization fault")?;
        let mut current = vec![0; original.len()];
        s.bytes(manager + 0x40, &mut current)
            .ok_or("unreadable station table")?;
        if current != original
            || s.ptr(base() + MANAGER) != Some(manager)
            || s.u32(manager + 0x840) != Some(total as u32)
            || s.u32(manager + 0x964) != Some(unlocked as u32)
        {
            return Err("station changed during construction");
        }
        let mut published = original.clone();
        published.copy_within(unlocked * 8..total * 8, (unlocked + 1) * 8);
        published[unlocked * 8..(unlocked + 1) * 8]
            .copy_from_slice(&(station as u64).to_le_bytes());
        if s.write(manager + 0x40, &published).is_none()
            || s.write(manager + 0x840, &((total + 1) as u32).to_le_bytes())
                .is_none()
            || s.write(manager + 0x964, &((unlocked + 1) as u32).to_le_bytes())
                .is_none()
        {
            // Restore the full original table, including its unused tail slot.
            let restored = s.write(manager + 0x40, &original).is_some()
                & s.write(manager + 0x840, &(total as u32).to_le_bytes())
                    .is_some()
                & s.write(manager + 0x964, &(unlocked as u32).to_le_bytes())
                    .is_some();
            return Err(if restored {
                "station publication failed; original registry restored"
            } else {
                "station publication and rollback failed"
            });
        }
        let recovered = self.station != 0;
        self.station = station;
        self.manager = manager;
        if recovered {
            self.vehicle = Vehicle::default();
            self.personal = Personal::new().ok_or("personal receiver reset failed")?;
        }
        HOOK_GATE.store(1, Ordering::Release);
        log("spotify station added to the radio");
        Ok(true)
    }
    /// Takes it off again.
    pub fn restore(&self) {
        let s = &Game;
        HOOK_GATE.store(0, Ordering::Release);
        if self.station == 0 {
            return;
        }
        let Some(_lock) = s.lock() else { return };
        let Some(manager) = s.ptr(base() + MANAGER) else {
            return;
        };
        let Some(total) = s.u32(manager + 0x840) else {
            return;
        };
        let Some(unlocked) = s.u32(manager + 0x964) else {
            return;
        };
        let total = total as usize;
        let unlocked = unlocked as usize;
        if !(STOCK_COUNT + 1..=MAX_STATIONS).contains(&total)
            || !(MIN_UNLOCKED + 1..=total).contains(&unlocked)
        {
            return;
        }
        let mut current = vec![0; total * 8];
        if s.bytes(manager + 0x40, &mut current).is_none() {
            return;
        }
        let slots: Vec<_> = current
            .chunks_exact(8)
            .enumerate()
            .filter(|(_, p)| u64::from_le_bytes((*p).try_into().unwrap()) == self.station as u64)
            .map(|(i, _)| i)
            .collect();
        let [slot] = slots.as_slice() else { return };
        if *slot >= unlocked {
            return;
        }
        let mut removed = current.clone();
        removed.copy_within((slot + 1) * 8..total * 8, slot * 8);
        removed[(total - 1) * 8..].fill(0);
        if s.write(manager + 0x40, &removed).is_none()
            || s.write(manager + 0x840, &((total - 1) as u32).to_le_bytes())
                .is_none()
            || s.write(manager + 0x964, &((unlocked - 1) as u32).to_le_bytes())
                .is_none()
        {
            let restored = s.write(manager + 0x40, &current).is_some()
                & s.write(manager + 0x840, &(total as u32).to_le_bytes())
                    .is_some()
                & s.write(manager + 0x964, &(unlocked as u32).to_le_bytes())
                    .is_some();
            log(if restored {
                "error: station removal failed; live registry restored"
            } else {
                "error: station removal and rollback failed"
            });
        }
        // The title may retain station/descriptor references; never free them.
    }
    fn coords(&self, s: &Game, entity: [u64; 2]) -> Option<Vec3> {
        let v = s.native(self.natives[COORDS], &[entity[0], entity[1], 1])?;
        // three floats packed into the answer
        Some(Vec3 { x: f32::from_bits(v[0] as u32), y: f32::from_bits((v[0] >> 32) as u32), z: f32::from_bits(v[1] as u32) })
    }

    /// Turns the radio the player hears, the car's or their own, to a station: ours or one of the game's.
    /// Switched on first, if it is off.
    /// What the game's own command for this does, which only knows the game's stations: it finds the
    /// receiver and hands it a request with the station in it.
    pub fn tune(&self, hash: u32, radio: Radio) -> bool {
        #[repr(C)]
        struct Request {
            station: u64,
            begun: u32,
            script: u32,
            source: u32,
            now: u8,
            forced: u8,
        }
        let s = &Game;
        let Some(_lock) = s.lock() else { return false };
        let Some(manager) = s.ptr(base() + MANAGER) else { return false };
        let station = if hash == STATION_KEY { self.station as u64 } else { s.call(FIND_STATION, &[manager as u64, u64::from(hash)]).unwrap_or(0) };
        // the headphones' own radio is the one that is heard only once it is on
        let receiver = if radio == Radio::Headphones { self.own(s).unwrap_or(0) as u64 } else { s.call(RECEIVER, &[manager as u64, 1]).unwrap_or(0) };
        if station == 0 || receiver == 0 {
            return false;
        }
        let mut script = u32::MAX;
        if s.call(WHO_ASKS, &[&raw mut script as u64, 8, 0]).is_none() {
            return false;
        }
        if radio != Radio::Heard && s.call(SWITCH_ON, &[receiver, u64::from(script), 0]).is_none() {
            return false;
        }
        let r = Request { station, begun: u32::MAX, script, source: 8, now: 1, forced: 0 };
        s.call(REQUEST, &[receiver, &raw const r as u64, 0]).is_some()
    }

    /// The headphones' own radio, there also while it is off; under the radios' lock.
    fn own(&self, s: &Game) -> Option<usize> {
        let (size, table) = (s.u32(self.manager + 0xfa0)?, s.ptr(self.manager + 0xfa8)?);
        s.call(OWN_RECEIVER, &[u64::from(size), table as u64]).map(|r| r as usize).filter(|r| *r != 0)
    }

    /// The player wears headphones or earbuds.
    pub fn headphones_worn(&self) -> bool {
        Game.call(WORN, &[]).is_some_and(|r| r & 0xff != 0)
    }

    /// The headphones' own radio is on and on this station: on foot, and in a car with the Keep Headphones mod.
    fn in_headphones(&self, s: &Game) -> Option<bool> {
        let _lock = s.lock()?;
        let receiver = self.own(s).unwrap_or(0);
        Some(receiver != 0 && s.u8(receiver + 0x3d7) == Some(1) && s.ptr(receiver + 0x1c0) == Some(self.station))
    }

    /// What the player's radio is doing now. `power`: the button that switches a portable radio is held.
    pub fn sample(&mut self, power: bool, in_view: bool) -> Option<State> {
        let s = &Game;
        let mut out = State::new();
        let paused = s.paused()?;
        out.radio_volume = s.radio_volume()?;
        out.flags = VALID | if paused { PAUSED } else { 0 } | if in_view { FOCUSED } else { 0 };
        let p = s.native(PED, &[])?;
        let ped = [p[0], p[1]];
        if ped == [0; 2] {
            return None;
        }
        let seated = s.truth(self.natives[SEATED], &ped)?;
        let index = s.native(INDEX, &[])?[0] as u32;
        let total = s.u32(self.manager + 0x840)?;
        let selected = index < total && s.native(NAME, &[u64::from(index)])?[0] as u32 == STATION_KEY;
        let retuning = s.truth(RETUNING, &[])?;
        let on_foot = s.truth(self.natives[ON_FOOT], &ped)?;
        let local_on = s.truth(LOCAL_ON, &[])?;
        if selected {
            out.flags |= SELECTED;
        }
        if s.truth(self.natives[SPEECH], &[])? {
            out.flags |= DIALOGUE;
        }
        if s.truth(self.natives[CINEMA], &[])? {
            out.flags |= CINEMATIC;
        }
        out.listener = self.coords(s, ped)?;
        let mut vehicle_ours = false;
        let mut vehicle_powered = false;
        if seated {
            let v = s.native(VEHICLE, &[ped[0], ped[1], 0])?;
            let vehicle = [v[0], v[1]];
            if vehicle != [0; 2] && s.truth(self.natives[EXISTS], &vehicle)? {
                out.source = self.coords(s, vehicle)?;
                let _lock = s.lock()?;
                let entity = s.call(0x35_0170, &[vehicle.as_ptr() as u64])?;
                let receiver = if entity != 0 { s.call(0x1be_5130, &[entity])? as usize } else { 0 };
                if receiver != 0 {
                    vehicle_ours = s.ptr(receiver + 0x1c0) == Some(self.station);
                    vehicle_powered = vehicle_ours && selected && !retuning && s.u8(receiver + 0x3d7) == Some(1) && s.call(0x512_35f0, &[entity])? & 255 != 0;
                }
            }
        }
        self.vehicle.apply(&mut out, seated, vehicle_ours, vehicle_powered);
        #[repr(C, align(16))]
        struct Camera([f32; 16]);
        let mut camera = Camera([0.; 16]);
        {
            let _lock = s.lock()?;
            s.call(0x520_bd90, &[camera.0.as_mut_ptr() as u64])?;
        }
        let c = camera.0;
        out.camera = Vec3 { x: c[12], y: c[13], z: c[14] };
        out.camera_right = Vec3 { x: c[0], y: c[1], z: c[2] };
        if s.call(0x12_ac20, &[])? & 255 != 0 {
            out.flags |= WHEEL;
        }
        words::set_on_foot(on_foot);
        let h = words::hints();
        let bit = |on: bool, k: u32| u32::from(on) << k;
        let input = PersonalInput {
            now_ms: out.timestamp_ns / 1_000_000,
            flags: bit(on_foot, 0)
                | bit(on_foot, 1)
                | bit(index == 255, 2)
                | bit(selected, 3)
                | bit(retuning, 4)
                | bit(paused, 5)
                | bit(power, 6)
                | bit(index < total && !selected, 7)
                | bit(on_foot && index == 255 && !local_on, 8),
            shortcut: 0,
            station: h.station,
            prompt: h.prompt,
            volume: h.volume,
            style_off: h.style_off,
            label_at: h.label_at,
            prompt_at: h.prompt_at,
        };
        self.personal.step(&input, &mut out);
        if self.in_headphones(s)? && selected && !retuning {
            out.flags = by_headphones(out.flags);
        }
        Some(out)
    }
}

/// Song name, cover and power for the wheel; None: nothing to say (loading).
pub fn show(state: Option<&State>, song: Option<(&str, &str)>, cover: Option<&tile::Pixels>, cover_id: u64) {
    let flags = state.map_or(0, |s| s.flags);
    words::publish(song, flags);
    tile::publish(cover, cover_id, flags);
}

/// The mod stops: no hook runs any more once this returns.
pub fn close_hooks() {
    HOOK_GATE.store(0, Ordering::Release);
    drop(LIFETIME.write());
}

pub fn now() -> u64 {
    sound::now()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Keep Headphones changes these bytes before this mod looks at them.
    #[test]
    fn keep_headphones_does_not_get_in_the_way() {
        const HOOKED: &[(usize, usize)] = &[
            (0x1cf_4740, 15), (0x384_fe90, 13), (0xad_8590, 12), (0x64_3db0, 11), (0xad_8855, 5), (0x17f_1fa6, 5), (0x17f_1fb2, 5), (0x58c_bd7c, 5), (0x4c0_87f4, 5),
            (0x4c0_8765, 5), (0x4c0_895d, 5), (0x4c0_8895, 5), (0x4c0_bc30, 5), (0x4c0_bd60, 5), (0x12_7204, 5), (0x4c0_7eef, 5),
            (0x4c0_e4c9, 5), (0x4bf_b1fd, 5), (0x4bf_b2c2, 5), (0x197_6f58, 5), (0x4c1_07ae, 5), (0x4c0_471b, 5), (0x4c0_468d, 5),
        ];
        for (at, code) in SIGNATURES {
            for (hook, len) in HOOKED {
                assert!(at + code.len() <= *hook || hook + len <= *at, "{at:#x} is changed at {hook:#x}");
            }
        }
    }

    #[test]
    fn headphones_play_in_a_car_with_another_station() {
        let mut s = State::new();
        s.flags = VALID | SELECTED;
        Vehicle::default().apply(&mut s, true, false, false);
        assert!(!sound::radio_on(s.flags), "the car plays something else");
        let f = by_headphones(s.flags | PAUSED);
        assert!(sound::radio_on(f));
        assert_eq!(f & (HEADPHONES | INTERIOR | PAUSED), HEADPHONES | PAUSED);
    }
}
