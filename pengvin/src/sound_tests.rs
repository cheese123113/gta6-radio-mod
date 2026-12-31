// SOUND_TEST=1 runs the capture for real. tools/sound-test.sh does that on a sound server of its own, with a
// pretend player ("radio-test") and pretend speakers ("desk"), so nothing is heard or changed on this PC.

use crate::sound::{INTERIOR, POWERED, SELECTED, Speaker, State, Tap, VALID, Vec3};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Ear {
    heard: Mutex<Vec<f32>>,
    silent: AtomicBool,
    flushed: AtomicU32,
}
struct Hands(Arc<Ear>);
impl Speaker for Hands {
    fn write(&self, samples: &[f32]) -> usize {
        self.0.heard.lock().unwrap().extend(samples);
        samples.len()
    }
    fn flush(&self) {
        self.0.flushed.fetch_add(1, Ordering::Relaxed);
    }
    fn silent(&self) -> bool {
        self.0.silent.load(Ordering::Relaxed)
    }
}

struct Player(Child);
impl Player {
    /// A 440 Hz tone, this loud, until dropped.
    fn new(folder: &std::path::Path, loud: f32) -> Player {
        let wav = folder.join(format!("tone-{loud}.wav"));
        let n = 48000 * 40;
        let mut b = Vec::new();
        b.extend(b"RIFF");
        b.extend((36 + n * 4u32).to_le_bytes());
        b.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
        b.extend(48000u32.to_le_bytes());
        b.extend(192000u32.to_le_bytes());
        b.extend(b"\x04\0\x10\0data");
        b.extend((n * 4).to_le_bytes());
        for k in 0..n {
            let v = ((k as f32 * 440.0 / 48000.0 * std::f32::consts::TAU).sin() * loud * 32767.0) as i16;
            b.extend(v.to_le_bytes());
            b.extend(v.to_le_bytes());
        }
        std::fs::write(&wav, b).unwrap();
        let c = Command::new("pw-cat").args(["-p", "-P", "{ application.name=\"Radio-Test\" node.name=\"radio-test\" }"]).arg(&wav).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(500));
        Player(c)
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Where the player's sound goes now, and its volume limits.
fn goes_to() -> (Vec<String>, String) {
    let links = String::from_utf8(Command::new("pw-link").arg("-l").output().unwrap().stdout).unwrap();
    let mut out = Vec::new();
    let mut ours = false;
    for l in links.lines() {
        if !l.starts_with(' ') {
            ours = l.starts_with("radio-test:");
        } else if ours && let Some(to) = l.trim().strip_prefix("|-> ") {
            out.push(to.split(':').next().unwrap().to_owned());
        }
    }
    out.sort();
    out.dedup();
    let dump = String::from_utf8(Command::new("pw-dump").output().unwrap().stdout).unwrap();
    let all: serde_json::Value = serde_json::from_str(&dump).unwrap();
    let node = all.as_array().unwrap().iter().find(|o| o["info"]["props"]["node.name"] == "radio-test" && o["type"] == "PipeWire:Interface:Node");
    let p = node.and_then(|n| n["info"]["params"]["Props"].as_array().and_then(|a| a.iter().find_map(|p| p["params"].as_array().cloned()))).unwrap_or_default();
    let get = |k: &str| p.iter().position(|v| v == k).and_then(|i| p.get(i + 1)).map_or("?".into(), ToString::to_string);
    (out, format!("{}..{}", get("channelmix.min-volume"), get("channelmix.max-volume")))
}

fn state(flags: u32) -> State {
    State { flags: VALID | flags, ..State::new() }
}

fn run(t: &mut Tap, seconds: f32, flags: u32, player: f32, change: impl Fn(&mut State)) {
    let end = Instant::now() + Duration::from_secs_f32(seconds);
    while Instant::now() < end {
        let mut s = state(flags);
        change(&mut s);
        assert!(t.round(&s, player), "{}", t.status);
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn level(x: &[f32], side: usize) -> f32 {
    let v: Vec<f32> = x.iter().skip(side).step_by(2).copied().collect();
    (v.iter().map(|v| v * v).sum::<f32>() / v.len().max(1) as f32).sqrt()
}

#[test]
fn the_capture_works() {
    if std::env::var("SOUND_TEST").is_err() {
        return;
    }
    let folder = PathBuf::from(std::env::var("SOUND_FOLDER").unwrap());
    const ON: u32 = SELECTED | POWERED | INTERIOR;
    if std::env::var("SOUND_CRASH").is_ok() {
        // the part of the game that is killed
        let mut t = Tap::new(&folder, "radio-test", Box::new(Hands(Arc::default()))).unwrap();
        run(&mut t, 60.0, ON, 1.0, |_| {});
        return;
    }
    let player = Player::new(&folder, 0.4);
    let before = goes_to();
    assert_eq!(before.0, ["desk"]);
    let ear = Arc::new(Ear::default());
    let mut t = Tap::new(&folder, "radio-test", Box::new(Hands(ear.clone()))).unwrap();
    let began = Instant::now();
    while t.stats.ready == 0 {
        run(&mut t, 0.02, ON, 1.0, |_| {});
        assert!(began.elapsed() < Duration::from_secs(3), "{}", t.status);
    }
    println!("led over in {:?}", began.elapsed());
    let now = goes_to();
    assert!(now.0.len() == 1 && now.0[0].starts_with("gta6-radio.silent"), "{now:?}");
    let take = |t: &mut Tap, seconds: f32, flags: u32, player: f32, change: &dyn Fn(&mut State)| {
        run(t, 1.0, flags, player, change);
        ear.heard.lock().unwrap().clear();
        run(t, seconds, flags, player, change);
        std::mem::take(&mut *ear.heard.lock().unwrap())
    };
    let x = take(&mut t, 2.0, ON, 1.0, &|_| {});
    let left: Vec<f32> = x.iter().step_by(2).copied().collect();
    let seconds = left.len() as f32 / 48000.0;
    let waves = left.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32 / seconds;
    println!("{seconds:.2} s of sound in 2 s, {waves:.1} Hz, level {:.4}", level(&x, 0));
    assert!((1.9..2.1).contains(&seconds) && (waves - 440.0).abs() < 2.0, "whole, and in tune");
    assert!((level(&x, 0) - 0.05).abs() < 0.008, "as loud as the game's stations");
    let jump = left.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    assert!(jump < 0.071 * 0.0576 * 1.5, "no clicks: {jump}");
    // half on the game's slider
    let x = take(&mut t, 0.5, ON, 1.0, &|s| s.radio_volume = 0.5);
    assert!((level(&x, 0) - 0.025).abs() < 0.005, "{}", level(&x, 0));
    // outside, the car 5 m to the right of the camera
    let out = |s: &mut State| {
        s.source = Vec3 { x: 5.0, y: 0.0, z: 0.0 };
        s.camera_right = Vec3 { x: 1.0, y: 0.0, z: 0.0 };
    };
    let x = take(&mut t, 0.5, SELECTED | POWERED, 1.0, &out);
    println!("outside: left {:.4}, right {:.4}", level(&x, 0), level(&x, 1));
    assert!(level(&x, 1) > 0.02 && level(&x, 0) < 0.003);
    // radio off, then the pause menu: nothing more is written
    let x = take(&mut t, 0.5, SELECTED | INTERIOR, 1.0, &|_| {});
    assert!(x.is_empty() && ear.flushed.load(Ordering::Relaxed) > 0);
    take(&mut t, 0.2, ON, 1.0, &|_| {});
    ear.silent.store(true, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(60));
    ear.heard.lock().unwrap().clear();
    std::thread::sleep(Duration::from_millis(400));
    assert!(ear.heard.lock().unwrap().is_empty(), "silent although no frame came");
    ear.silent.store(false, Ordering::Relaxed);
    // everything back
    drop(t);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(goes_to(), before);
    drop(player);
    // a player turned down to half (an eighth as loud) is no quieter on the radio
    let player = Player::new(&folder, 0.4 / 8.0);
    let mut t = Tap::new(&folder, "radio-test", Box::new(Hands(ear.clone()))).unwrap();
    let x = take(&mut t, 1.0, ON, 0.125, &|_| {});
    println!("turned down: level {:.4}", level(&x, 0));
    assert!((level(&x, 0) - 0.05).abs() < 0.008);
    drop(t);
    std::thread::sleep(Duration::from_millis(200));
    // the game crashes
    let mut game = Command::new(std::env::current_exe().unwrap()).args(["the_capture_works", "--nocapture"]).env("SOUND_CRASH", "1").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    let during = goes_to();
    assert!(during.0[0].starts_with("gta6-radio.silent"), "{during:?}");
    game.kill().unwrap();
    game.wait().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    println!("after a crash: {:?}", goes_to());
    assert_eq!(goes_to().0, ["desk"], "heard again by itself");
    let mut t = Tap::new(&folder, "nobody", Box::new(Hands(ear.clone()))).unwrap();
    run(&mut t, 0.1, 0, 1.0, |_| {});
    drop(t);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(goes_to(), before, "and the rest at the next start");
    drop(player);
}
