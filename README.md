# GTA 6 radio mod

A radio menu for the PC ports of GTA 6 (game build 1.0.2.1): pick any song on the radio, in a car or on
earbuds. Songs are sorted by station, with favourites, a queue, recently played songs and a search.

Current version: 16.1.1.

| Folder | For |
|---|---|
| `src/` | Windows ports that load `.dll` mods, such as Suspect: the game's own songs, no Spotify |
| `pengvin/` | PengVIn on Linux: the same menu, plus Spotify through Spotifast |

The keys, the drawing and the song logic are the same files in both.

The Windows version of 16.1.1 has been built and tested outside the game only. The last one used in the game on
Windows was 12.3 (Suspect Native 3.1.1).

## Install (Windows)

Close the game and put `radio.dll` in the port's mods folder, in place of an older one. For Suspect that is
`%LOCALAPPDATA%\Suspect\mods`. Favourites and settings are kept. It writes `radio.log` beside itself.

## Controls

A radio has to be playing, in a car or on earbuds. While the menu is open the game gets no input.

| Keyboard | Xbox | PlayStation | What it does |
|---|---|---|---|
| U in Suspect and PengVIn, F3 elsewhere | RB + D-pad down | R1 + D-pad down | open and close the menu |
| Up / Down, Page Up / Page Down, mouse wheel | D-pad | D-pad | move |
| Enter | A | cross | open or play |
| Left, Esc | B | circle | go back; Esc and B also close |
| Tab | View | touchpad | search |
| F / Q | Y / X | triangle / square | favourite / add to the queue |
| N / B | RB / LB | R1 / L1 | next / back |
| X | RS | R3 | shuffle |
| R | | | repeat |
| , / . | | | jump 10 seconds |

On Windows the menu shows Xbox signs, or PlayStation signs when such a pad is plugged in. While VISE's menu is open
the radio menu stays closed.

## Build

`cargo build --release` with Rust on Windows; the mod is `target\release\radio.dll`. On Linux:
`cargo zigbuild --release --target x86_64-pc-windows-gnu`.

Some tests need files that are not in this repository, given as environment variables: `GAME_EXE`, `SUSPECT_DLL`
and `VISE_DLL`. No game files are included here.

The PengVIn version is built with `cargo build --release` in `pengvin/`. It needs PengVIn's `pengvin-mod` crate (MIT)
in a folder beside this repository, and PipeWire's development files.

## Credit and licence

Finding the game and running script commands is ported from
[WorldSmith](https://github.com/worldsmithh/WorldSmithTrainerVI) by worldsmithh. Song titles, artists and years
come from the gta.wiki page on the game's radio stations. In the PengVIn version, Spotify as a
station and its sound come from PengVIn's Spotify Radio by Dot and from LARP-SpotifyRadio by SardineCat. Fonts: Selawik and
Liberation Sans (SIL Open Font License). Not connected to Rockstar Games or Spotify.

GPL-3.0-or-later, see `LICENSE`.
