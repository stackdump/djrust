//! The balance targets: what a finished mix should measure, by genre. **One table, two readers**: the auto master
//! ([`super::master_auto`]) takes its corrections from it, and `beatscript listen` warns with it, so a mix the master would
//! have to bend is a mix `listen` says is out.
//!
//! **Provisional** (2026-12-30): set from measurements, not from listening. To change a target, edit the rows here and
//! nothing else; bump [`super::master_auto::AUTO_VERSION`] when a change moves the sound (render caches are keyed by it).
//!
//! Bands are in dB relative to the mix's own RMS (its level is taken out), measured as `beatscript listen` measures them, at
//! 22.05 kHz: sub 20-60 Hz, low 60-250, low-mid 250-500, mid 500-2k, high-mid 2k-6k, high 6k up.
//!
//! | Profile | Where its bands come from |
//! |---|---|
//! | acid | the median of six renders of the reference acid box (`acid.vevr.se`, seeds 1-6, 72 bars each) |
//! | club | one third the reference, two thirds the median of the eight other four-on-the-floor genres of `gen@7` (the same kick and bass line under other voices, so the reference pulls them but does not define them) |
//! | breaks | the median of `gen@7` dnb, dubstep, garage and trap |
//! | song | the median of `gen@7` blues, bossa, country, funk, jazz, lofi, metal, reggae and synthwave |
//! | ambient | `gen@7` ambient (no drums: nothing else is like it) |
//! | broad | the median of all 23 genres, with wide tolerances: used when no genre is known |
//!
//! The targets' matrix is `gen@7`, 23 genres, seeds 1-3, standard length. Only acid has a reference of its own: the other rows
//! say which tracks are unlike their family, not that the family is right.
//!
//! [`Genre::made`] is the newest generator, `gen@8`, seeds 1, 2, 3, 42 and 1234, which `beatscript balance` holds to this table.

/// The six bands' names, low to high.
pub const BANDS: [&str; 6] = ["sub", "low", "low_mid", "mid", "high_mid", "high"];

/// What a mix of a genre should measure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Targets {
    /// The profile the bands come from (the module's table).
    pub profile: &'static str,
    /// Each band, dB relative to the mix's RMS.
    pub bands: [f64; 6],
    /// How far each band may be from it, dB either way.
    pub tolerance: [f64; 6],
    /// The bass part over the kick, LU, both as they sit in the mix: least and most.
    pub bass_to_kick: (f64, f64),
    /// The largest step in loudness between one section and the next, LU.
    pub section_step: f64,
    /// The widest the whole mix should be: the side's share of the energy, 0..1. There is no least width: the reference
    /// is mono.
    pub width_max: f64,
    /// The widest the part of the mix under [`MONO_BELOW_HZ`] may be, same measure.
    pub sub_width_max: f64,
    /// Integrated loudness, LUFS, and the true-peak ceiling, dBTP.
    pub lufs: f64,
    pub true_peak: f64,
}

/// The low end is kept mono under this.
pub const MONO_BELOW_HZ: f64 = 120.0;

/// The highs vary most by taste and by kit (and the reference's hats sit above 7.6 kHz), so they are given the most room.
const TOLERANCE: [f64; 6] = [4.0, 3.0, 4.0, 4.0, 6.0, 7.0];

const BASE: Targets = Targets {
    profile: "broad",
    bands: [-5.5, -3.5, -9.5, -11.0, -13.5, -17.5],
    tolerance: [6.0, 4.0, 6.0, 6.0, 9.0, 10.0],
    // the reference's three measured boxes sit at -0.2, +1.5 and +3.6 LU
    bass_to_kick: (-6.0, 6.0),
    // the reference moves 1 to 3 LU over a whole track and gen@2 about 2; 10 LU is heard as half as loud, so 6 keeps a
    // breakdown a breakdown without the listener reaching for the volume
    section_step: 6.0,
    width_max: 0.4,
    sub_width_max: 0.05,
    lufs: -14.0,
    true_peak: -1.0,
};

/// No known genre.
pub const BROAD: Targets = BASE;
const REF: Targets = Targets { profile: "acid", bands: [-7.0, -2.0, -12.0, -10.0, -21.5, -25.0], tolerance: TOLERANCE, bass_to_kick: (-2.0, 5.5), ..BASE };
const CLUB: Targets = Targets { profile: "club", bands: [-5.5, -3.0, -10.0, -11.5, -17.0, -20.0], tolerance: TOLERANCE, bass_to_kick: (-5.0, 5.0), ..BASE };
const BREAKS: Targets = Targets { profile: "breaks", bands: [-6.5, -4.0, -9.5, -10.5, -10.0, -13.0], tolerance: TOLERANCE, ..BASE };
const SONG: Targets = Targets { profile: "song", bands: [-6.5, -3.0, -10.5, -10.5, -12.5, -14.5], tolerance: TOLERANCE, ..BASE };
const AMBIENT: Targets = Targets { profile: "ambient", bands: [-28.5, -0.5, -11.0, -13.5, -23.5, -17.5], tolerance: [12.0, 3.0, 4.0, 4.0, 6.0, 7.0], ..BASE };

/// One genre: its targets, and what the generator's tracks of it measure before any master.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Genre {
    pub name: &'static str,
    pub targets: Targets,
    /// The median of `gen@8`'s five seeds, the bands as in [`Targets::bands`]: the auto master's fixed EQ is what it takes to
    /// bring this inside the tolerance. All of it is inside now, so every genre's EQ is flat: the mix does what the EQ would.
    /// (`gen@7`'s acid and trap were outside, and `gen@8` puts them right in the mix.)
    pub made: [f64; 6],
}

const fn made(name: &'static str, targets: Targets, made: [f64; 6]) -> Genre {
    Genre { name, targets, made }
}

/// Every genre the generator knows, by name.
#[rustfmt::skip]
pub const GENRES: &[Genre] = &[
    made("acid", REF, [-5.0, -3.3, -9.7, -11.0, -16.9, -21.0]),
    made("ambient", AMBIENT, [-28.1, -0.8, -10.6, -13.3, -23.4, -17.5]),
    made("blues", SONG, [-6.9, -3.3, -9.5, -9.9, -11.7, -13.3]),
    made("bossa", SONG, [-5.6, -3.1, -12.9, -10.4, -12.6, -14.6]),
    made("country", SONG, [-6.6, -3.8, -10.1, -9.4, -11.0, -13.4]),
    made("deephouse", CLUB, [-5.0, -3.5, -8.4, -13.1, -16.1, -19.1]),
    made("dnb", BREAKS, [-10.2, -3.9, -10.2, -9.5, -9.0, -9.9]),
    made("dubstep", BREAKS, [-6.5, -3.5, -11.9, -10.0, -10.3, -12.7]),
    made("edm", CLUB, [-5.0, -3.3, -9.5, -12.0, -15.3, -17.5]),
    made("electro", CLUB, [-4.1, -4.8, -8.5, -11.2, -13.3, -17.4]),
    made("funk", SONG, [-8.2, -3.7, -9.6, -9.9, -9.9, -9.6]),
    made("garage", BREAKS, [-6.7, -4.2, -7.7, -10.5, -10.2, -13.8]),
    made("house", CLUB, [-5.0, -3.3, -10.5, -11.9, -15.0, -17.3]),
    made("italo", CLUB, [-5.4, -4.0, -8.9, -9.1, -14.7, -16.7]),
    made("jazz", SONG, [-5.6, -2.7, -11.2, -12.1, -15.0, -18.1]),
    made("lofi", SONG, [-7.8, -1.9, -12.6, -13.0, -12.4, -17.9]),
    made("metal", SONG, [-5.9, -2.9, -12.6, -10.8, -12.0, -17.7]),
    made("reggae", SONG, [-6.8, -3.9, -8.4, -12.9, -14.6, -10.2]),
    made("speedcore", CLUB, [-5.4, -3.3, -8.2, -12.4, -15.8, -20.0]),
    made("synthwave", SONG, [-6.5, -3.0, -10.1, -10.4, -12.4, -14.4]),
    made("techno", CLUB, [-5.2, -2.7, -11.3, -13.3, -15.5, -17.6]),
    made("trance", CLUB, [-5.2, -3.2, -9.9, -11.9, -14.7, -17.8]),
    made("trap", BREAKS, [-4.8, -4.9, -8.0, -9.6, -14.8, -14.0]),
];

/// A genre's row (any case).
pub fn genre(name: &str) -> Option<&'static Genre> {
    GENRES.iter().find(|g| g.name.eq_ignore_ascii_case(name))
}

/// The targets of a genre, or the broad ones when it is not known.
pub fn targets(name: Option<&str>) -> Targets {
    name.and_then(genre).map_or(BROAD, |g| g.targets)
}

impl Targets {
    /// How far a band is outside its tolerance, dB: over 0 too much, under 0 too little, 0 inside.
    pub fn outside(&self, band: usize, value: f64) -> f64 {
        let d = value - self.bands[band];
        let t = self.tolerance[band];
        if d > t {
            d - t
        } else if d < -t {
            d + t
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_generated_genre_has_one_row() {
        assert_eq!(GENRES.len(), 23);
        for w in GENRES.windows(2) {
            assert!(w[0].name < w[1].name, "{} before {}", w[0].name, w[1].name);
        }
        assert_eq!(genre("Acid").unwrap().targets.profile, "acid");
        assert_eq!(targets(Some("polka")), BROAD);
        assert_eq!(targets(None).profile, "broad");
    }

    #[test]
    fn outside_is_measured_from_the_edge_of_the_tolerance() {
        let t = targets(Some("acid"));
        assert_eq!(t.outside(2, t.bands[2] + t.tolerance[2]), 0.0);
        assert_eq!(t.outside(2, t.bands[2] + t.tolerance[2] + 1.5), 1.5);
        assert_eq!(t.outside(2, t.bands[2] - t.tolerance[2] - 2.0), -2.0);
    }
}
