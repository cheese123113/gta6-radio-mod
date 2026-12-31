// What the phone's music is played by. The phone makes no sound of its own: as with the radio menu, it is a radio
// the player hears that plays Spotify, in the headphones or in the vehicle.

/// How the game is now.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts {
    /// a radio is heard, and it is on Spotify
    pub radio: bool,
    pub spotify: bool,
    /// in a vehicle, where the game itself takes the headphones off
    pub seated: bool,
    pub headphones: bool,
}

/// A radio to put on Spotify.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Radio {
    /// the one that is heard
    #[default]
    Heard,
    /// the vehicle's, which is off
    Vehicle,
    /// the headphones', which is off
    Headphones,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Way {
    /// it plays Spotify already
    Ready,
    Tune(Radio),
    /// nothing to hear it with
    Nothing,
}

pub fn way(f: Facts) -> Way {
    match f {
        Facts { radio: true, spotify: true, .. } => Way::Ready,
        Facts { radio: true, .. } => Way::Tune(Radio::Heard),
        Facts { seated: true, .. } => Way::Tune(Radio::Vehicle),
        Facts { headphones: true, .. } => Way::Tune(Radio::Headphones),
        _ => Way::Nothing,
    }
}

impl Facts {
    pub fn heard(&self) -> bool {
        self.radio && self.spotify
    }

    /// For the top of the player page.
    pub fn output(&self, tuning: bool) -> &'static str {
        match self {
            _ if tuning && !self.heard() => "Connecting\u{2026}",
            f if f.radio && f.seated => "Car radio",
            f if f.radio || f.headphones && !f.seated => "Headphones",
            f if f.seated => "Car radio is off",
            _ => "No headphones",
        }
    }
}
