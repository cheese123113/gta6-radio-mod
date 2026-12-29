# GTA 6 radio mod

A radio menu for the PC ports of GTA 6 (game build 1.0.2.1): pick any song on the radio, in a car or on
earbuds. Songs are sorted by station, with favourites, a queue, recently played songs and a search.

Current version: 12.3. It has been used in Suspect Native 3.1.1; v12 was used in Larp More Better 0.9.1.

## Install

Close the game and put `radio.dll` (see Releases) in the port's mods folder. For Suspect that is
`%LOCALAPPDATA%\Suspect\mods`.

## Keys

| Key | What it does |
|---|---|
| U in Suspect, F3 elsewhere | open and close the menu (a radio has to be playing) |
| Up / Down, Page Up / Page Down | move |
| Right or Enter | open or play |
| Left | go back |
| Tab | search |
| Esc | leave the search, or close |
| F / Q | favourite / add to the queue |
| N / B | next / back |
| R / X | repeat / shuffle |
| , / . | jump 10 seconds |

While VISE's menu is open the radio menu stays closed, because both use the arrow keys.

## Build

`cargo build --release` with Rust on Windows; the mod is `target\release\radio.dll`.

Some tests need files that are not in this repository, given as environment variables: `RADIO_SONGS` (the song
list written by the game), `GAME_EXE`, `SUSPECT_DLL` and `VISE_DLL`. No game files are included here.

## Credit and licence

Finding the game and running script commands is ported from
[WorldSmith](https://github.com/worldsmithh/WorldSmithTrainerVI) by worldsmithh. Song titles, artists and years
come from the gta.wiki page on the game's radio stations. GPL-3.0-or-later, see `LICENSE`.
