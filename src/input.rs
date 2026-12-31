// The pad as the game reads it (GameInput's button bits and layout). Same names and values as in PengVIn's
// mod interface, so that ../pengvin/src/keys.rs works with both.
#![allow(dead_code)]

pub const PAD_VIEW: u32 = 1 << 1;
pub const PAD_A: u32 = 1 << 2;
pub const PAD_B: u32 = 1 << 3;
pub const PAD_X: u32 = 1 << 4;
pub const PAD_Y: u32 = 1 << 5;
pub const PAD_DPAD_UP: u32 = 1 << 6;
pub const PAD_DPAD_DOWN: u32 = 1 << 7;
pub const PAD_DPAD_LEFT: u32 = 1 << 8;
pub const PAD_DPAD_RIGHT: u32 = 1 << 9;
pub const PAD_LEFT_SHOULDER: u32 = 1 << 10;
pub const PAD_RIGHT_SHOULDER: u32 = 1 << 11;
pub const PAD_LEFT_THUMB: u32 = 1 << 12;
pub const PAD_RIGHT_THUMB: u32 = 1 << 13;

/// All pads together, as the game puts them together each frame.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    pub buttons: u32,
    pub triggers: [f32; 2],
    pub sticks: [f32; 4],
}
