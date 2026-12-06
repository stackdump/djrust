# A Klatt voice for sung BeatScript: `voice-klatt` and `voice-klatt-robot`

Branch `feat/klatt-voice` (djrust). It is built on `vox-sibilance-research` (2bfa80c, the sibilance fix in
[vox-sibilance.md](vox-sibilance.md)), which is still unmerged. That branch sits directly on `origin/main`
(22433d7), so no rebase was needed. This is research for Matt to judge by ear. Nothing here is merged, tagged
or deployed.

**What it is.** It is a new formant voice: an LF glottal source through a Klatt cascade tract. Frication and
bursts go through Klatt's parallel branch, so the hiss follows the vowel's own formants. It adds a sung pitch's
transition (a scoop, and a spring from the note still held), a delayed, wandering vibrato, F1 tracking on high
notes, and a consonant pre-utterance that brings the vowel nearer the step. Two presets:

- **`klatt`**: natural-ish. Rd 1.1 (modal), a 70-cent scoop, a 6.5 Hz spring (damping 0.55), a vibrato of
  5.4 Hz and 32 cents from 320 ms, a little breath, pre-utterance 0.5.
- **`klatt-robot`**: stylized, since Matt prefers robotic. Rd 0.45 (pressed and buzzy), formants 40 % sharper,
  no vibrato or scoop, notes snapped on, pre-utterance 0.85 (chopped and tight).

Both presets now take `tract_damping` 0.7 ("medium"): Matt heard too much ring, and
[klatt-ring.md](klatt-ring.md) has the cause and the fix. The measurements below are from before it.

`sing "…" on melody voice=klatt` works as it stands. BeatScript reads its voices from djrust's `PRESETS`, so it
needs only the djrust bump. **Every existing preset renders bit for bit as before**: a test hashes their raw
output against hashes taken before this branch
(`the_voices_before_klatt_render_bit_for_bit_as_they_did`).

## 1. klatt-lf-synth: the license and provenance review

Repository: <https://github.com/KasumiKitsune/klatt-lf-synth>, reviewed at `c959587`. It has 4 commits, all
made on 2026-12-06 within 30 minutes (one 95 kLOC "initialize" commit, then three CI fixes), and 0 stars.

- **The license is MIT** ("Copyright (c) 2026 klatt-lf-synth contributors"), at the root and in `crates/klatt-wasm`.
  The crates inherit it through `license.workspace`.
- **Derived code without its notice.** `klatt-dsp/src/glottal_lf.rs` `LpNoiseSource` is the class of the same
  name in [chdh/klatt-syn](https://github.com/chdh/klatt-syn) `src/Klatt.ts`: the same `oldB = 0.75` at
  10 kHz, refitted to the new rate by matching the gain at 1 kHz. chdh/klatt-syn is MIT (© 2019 Christian
  d'Heureuse), so this is compatible. But klatt-lf-synth does not carry chdh's copyright notice, which the MIT
  license requires. Its comment calls the code "klsyn88". KLSYN88 itself was Sensimetrics' commercial code, but
  what is in the repository is chdh's port of the published model, not KLSYN88.
- **An unpublished source.** Many files say "1:1 port of `klatt-lf-synth/src/singing/*.ts`". No such
  TypeScript is public, so the provenance of the singing compiler, the pitch model and the acoustics module
  cannot be checked.
- **No GPL code found.** A search for espeak, GPL, Praat code, MBROLA, Festival/Flite, CMUdict and OpenJTalk
  found only mentions of Praat as a **file format** (TextGrid export), which is fine. The method names it cites
  are published papers: Fant's LF model and Rd, Saitou's F0 model, Sundberg's and Cantor Digitalis's F1 tuning,
  and Klatt 1980. Their parameter values are full of hand-tuned magic numbers, which suggests it was largely
  machine-generated. **Treat its claims (the "4x oversampled", "GCI-locked mucosal residual" and "C∞ 1/f
  flutter") as unverified.**
- **Its language data was not imported**: no English lexicon, ToBI, G2P, Mandarin or Japanese frontend, and
  no voice prints. BeatScript's CC0 phoneme set drives the voice.

**So: port the ideas, not the code.** `src/fx/klatt.rs` is written fresh from the papers it cites (Fant,
Liljencrants & Lin 1985; Fant 1995; Klatt 1980; Saitou et al. 2007; Sundberg 1987). It is shaped for a
streaming, real-time voice; klatt-lf-synth renders whole buffers with `Vec`s and a `OnceLock` table. The
module follows klatt-lf-synth's architecture and keeps both MIT notices (klatt-lf-synth's and chdh/klatt-syn's)
in its header.

## 2. What was ported, and how

| part | where | how |
|---|---|---|
| **LF glottal source** | `klatt::LfShape` | Rd sets Ra, Rk and Rg (Fant 1995). Per cycle `te`, `ε` and `α` are solved by bisection with fixed iteration counts (deterministic): `ε ta = 1 − e^{−ε(1−te)}`, and the open phase's area balances the return phase's. The shape is solved again only when Rd or the return-phase floor moves (the floor is two samples, so a pressed voice's closure does not alias). Each sample is one `exp` and one `sin`. The gain gives an RMS of 1/√3, so the level barely moves with Rd. |
| **Cascade/parallel tract, frication through the parallel branch** | `FormantVoice::sample_klatt`, `klatt::Frication` | The vowel goes through the 5-resonator cascade. The noise is Klatt's: four uniforms summed, low-passed at 460 Hz (his 10 kHz `y = x + 0.75 y1`), then differenced. It drives F2–F5 (where the tract is now, so the hiss follows the vowel and the formant shift) plus F6 and a bypass, with alternating signs. The amplitudes are relative dB from Klatt's Table III: s = A6 (at 6.5 kHz for 48 kHz); sh = A3–A6; f = the bypass and a little A6; th = mostly the bypass. Bursts by place: labial on the bypass, alveolar on A5/A6, velar on A2/A3. When voiced, the noise is halved in the second half of each period (Klatt's pitch-synchronous modulation). The bypass is rolled off from 6 kHz at 12 dB/oct, because flat noise to Nyquist is a cymbal. |
| **Consonant pre-utterance** | `preutter`, `KlattState::pace` | The onset's lead-in runs `gap / (gap − pre)` times faster, so voicing starts nearer the strike. On `sa`: 37 ms with `klatt`, 21 ms with `klatt-robot`, against 60 ms on every other voice. **It cannot start the consonant before the step.** The engine strikes a note on its step and has no lookahead. True pre-roll needs the note early (see §5). |
| **Pitch transition** | `klatt::PitchSpring`, `FormantLane::last_hz` | A second-order spring in cents (Saitou 2007), stepped each control period. A note struck while the last is still held (its vowel or coda gate open) springs from that pitch, with an underdamped overshoot of 5–60 cents. A note that is not tied scoops up `scoop` cents. `pitch_spring` 0 (the robot) snaps. |
| **Vibrato** | `sample_klatt` | It comes in after 40 % of `vibrato_delay`, with a smooth fade, and its rate and depth wander by ±`vibrato_wander` (deterministic). |
| **F1 tracking at high pitch** | `klatt::track_f1` | F1 is a smooth maximum of the vowel's own F1 and F0 + 40 Hz (capped at 1150 Hz). F2 is kept 250 Hz above it, and B1 is widened to 0.16 F0 above 220 Hz. Most of the lift a harmonic gets from sitting on F1 is given back (`(F1/F1')^0.8`), so a high note carries but does not jump. |

Skipped, as asked: voiceprint cloning, the Mandarin and Japanese frontends, the English lexicon and G2P, and the
"4x oversampled LF LUT" and "mucosal residual". With the floor on the return phase the aliasing is not audible
in the spectrograms, and a lookup table would have to be allocated.

**Real-time safety.** No allocation anywhere on the path: `KlattState` is fixed `f64`s and resonators, stored
in the pooled voice. Its fields are `serde(default)`, so transfer snapshots of the other voices round-trip. The
LF shape's solve is bounded (60 + 60 bisection steps plus 256 points). It runs at a note's start, or when Rd or
the two-sample floor moves, never per sample. `no_std` and `libm` throughout, so wasm32 renders the same bits.

## 3. Measurements

Everything was run locally on workbit while the machine was loaded (load average 18-23 on 14 cores):

- BeatScript `origin/main` `4886ff6`, built against this branch with
  `cargo build --config 'patch."https://github.com/stackdump/djrust".djrust.path=…'` (and `djrust-wallet`).
  Nothing in BeatScript changed.
- `examples/klatt_probe.rs` (this branch): one bare voice.

### The A/B program: `listen`, the vox part's ≥6 kHz band against its RMS, per section (dB)

The program is `klatt-ab.btw` beside this file (also `~/Workspace/vox-ab/klatt/klatt-voice-ab.btw`):

- `#! beatscript 2` and `#! name: klatt-voice-ab`, 140 BPM, E minor;
- Matt's two-bar melody from the sibilance probe;
- 12 sections of 2 bars each: an s-line ("she sells six sea shells so sweet / slow sun sets on the sea"), a
  k-line ("kick it back and keep it cool / come on crank the kick drum") and a vowel line ("oh ah oh ah …"),
  each sung by robot, talkbox, klatt and klatt-robot.

The track's loudness probe levels each section (LUFS −14.6 to −15.7 throughout), so the high band is read
against the section's own RMS.

| line | robot | talkbox | **klatt** | **klatt-robot** |
|---|---|---|---|---|
| s-line | −23.0 | −26.6 | **−27.8** | **−32.4** |
| k-line | −41.7 | −45.5 | −38.8 | −37.7 |
| vowel line | −59.1 | −43.4 | −47.8 | −68.9 |

- **The s:** 4.8 dB under robot's for klatt, 9.4 dB for klatt-robot. Both sit under talkbox's.
- **The k-line is 3–4 dB brighter above 6 kHz than robot's.** The coda t's and k's bursts go through A5/A6
  (alveolar) and A2/A3 (velar), which are crisper than the old single band-pass. That is still about 15 dB
  under robot's s-line. If Matt hears it as too clicky, lower `KLATT_BURST`.
- **klatt's vowel line has more >6 kHz than robot's** (−47.8 against −59.1). That is its breath (0.04 of
  aspiration through the tract), on purpose. klatt-robot has no breath and sits at −68.9.

### One bare voice, E4, 48 kHz (`cargo run --release --example klatt_probe`)

Columns:

- **vs vowel**: the consonant window's RMS (from 2 ms to 3 ms before voicing, at most 45 ms) against the
  settled vowel's (200–350 ms). Jongman et al. measured /s/ −10, /ʃ/ −9, /f/ −17 and /θ/ −18.
- **>6k / >10k**: the share of the window's energy above that frequency.
- **voice @ms**: when the vowel arrives (the first 5 ms window within 6 dB of the vowel and mostly under
  3 kHz).

| voice | syl | vs vowel | >6k | >10k | voice @ms |
|---|---|---|---|---|---|
| robot | sa | −13.8 | −2.3 | −7.4 | 60 |
| klatt | sa | −16.4 | −2.6 | **−12.6** | **37** |
| klatt-robot | sa | −16.1 | −2.9 | **−12.1** | **21** |
| robot | sha | −11.9 | −8.3 | −16.4 | 70 |
| klatt | sha | −12.6 | −8.8 | −19.9 | 42 |
| robot | fa | −17.2 | −1.0 | −4.5 | 55 |
| klatt | fa | −20.3 | −4.4 | −8.7 | 35 |
| robot | tha | −22.3 | −0.8 | −3.8 | 60 |
| klatt | tha | −22.6 | −5.2 | −9.3 | 37 |
| robot | ka | −22.3 | −14.1 | −19.8 | 57 |
| klatt | ka | −27.7 | −30.1 | −36.8 | 36 |
| robot | ta | −21.2 | −7.5 | −13.6 | 51 |
| klatt | ta | −27.1 | −11.1 | −20.5 | 33 |

- **The s is a band, not a cymbal.** Its share above 10 kHz fell from 18 % (robot, already fixed) to 5–6 %.
  Its level is Jongman's −10 to −18 dB under the vowel.
- **The vowel lands 23 ms (klatt) and 39 ms (klatt-robot) sooner** after the step on "sa".
- **High notes: "ee" at A5 is −6.8 dB (klatt) against −20.2 (robot).** The robot's vowel all but vanishes up
  there; F1 tracking keeps it within 1 dB of the voice's mid-range vowel (−5.7).

### CPU, one voice, "sa" notes of 250 ms for 60 s

The machine was loaded, so the timings vary by ±40 % between runs; the ratios hold.

| voice | ms per voice-second (two runs) | against robot |
|---|---|---|
| robot | 1.1 / 2.3 | 1× |
| talkbox | 1.9 / 3.6 | 1.6× |
| robot-choir (4 copies) | 4.0 / 8.7 | 3.7× |
| choir-aah (6 copies) | 8.9 / 14.1 | 7× |
| **klatt** | 3.6 / 7.6 | **3.2–3.3×** |
| **klatt-robot** | 2.1 / 3.4 | **1.5–1.9×** |

klatt costs about a third of what a choir does: well under 1 % of one core per voice.

### WASM size (djrust-npm cdylib, wasm32, release, before and after this branch)

| | before (2bfa80c) | after | change |
|---|---|---|---|
| raw | 6,149,174 | 6,182,020 | +32,846 (+0.53 %) |
| `wasm-opt -O3` (npm/build.sh's flags) | 4,618,723 | 4,635,166 | +16,443 (+0.36 %) |
| gzip −9 of that | 1,470,744 | 1,473,900 | +3,156 (+0.21 %) |

`wasm-bindgen` was skipped: the CLI installed here is 0.2.129, while npm/Cargo.lock pins 0.2.100. The
cdylib's lockfile also needed regenerating to build at all (`--locked` fails on the base too). The lockfile
was not committed.

### The WAVs (on workbit, not in git)

All are in `~/Workspace/vox-ab/klatt/`:

- `klatt-voice-ab.wav`: the whole program, 41 s;
- `voice-robot.wav`, `voice-talkbox.wav`, `voice-klatt.wav`, `voice-klatt-robot.wav`: 10.3 s each, the
  three lines on one voice;
- `spec-*.png`: their spectrograms;
- `listen.json`: the full analysis.

## 4. Tests

- `cargo test --release` (djrust, all 247 test binaries): 2641 passed, 0 failed. After the last tweak (the t burst), `--lib` (393) and `tests/voice.rs` (9) were run again: all pass
- New tests:
  - `fx::klatt`: an LF cycle has no net flow and peaks at −1 on closing; a tenser voice is brighter; the
    spring overshoots a little and settles; F1 stays above a high note; the noise is deterministic.
  - `fx::formant`: **the pre-Klatt voices are bit-identical**; the Klatt voices sing every onset with each of
    four codas, bounded and deterministic; the s sits −10 to −24 dB under its vowel with little top;
    pre-utterance brings the vowel nearer; a tied note springs from the last pitch while the robot snaps;
    F1 tracking keeps A5 audible.
- `tests/voice.rs` runs every `voice-*` instrument through the runner. It now includes `voice-klatt` and
  `voice-klatt-robot`: they render, stay deterministic and sit within 8 dB of the loudest voice.
- wasm32: `djrust-npm` builds for `wasm32-unknown-unknown` (release).
- BeatScript `check` on the A/B program: ok. The only warnings are words sounded out by the rules (sells,
  six, keep, crank and others).

## 5. To ship it (not done here)

1. Matt listens to `~/Workspace/vox-ab/klatt/` (`voice-*.wav`, or the whole `klatt-voice-ab.wav`) and decides.
2. Land `vox-sibilance-research` first (this branch is on top of it), then review and merge
   `feat/klatt-voice` into djrust main.
3. Bump BeatScript's pinned `djrust` and `djrust-wallet` revs (both, equal) and run
   `cargo update -p djrust -p djrust-wallet`. No BeatScript code changes: `voice=klatt` and
   `voice=klatt-robot` appear in `instruments`, the checker and the voice list through `PRESETS`. Re-bless any
   goldens that count the voices (djhost `vocals.rs` checks `PRESETS.len() + NEURAL_VOICES.len()`; it follows
   by itself).
4. Rebuild the browser WASM and deploy BeatScript as usual (+16 KB optimised, +3 KB gzipped).
5. Later, if wanted:
   - **True pre-roll.** Strike a Klatt note one step early and hold it in the runner for
     `step − consonant` ms, so the consonant leads and the vowel lands exactly on the step. This needs
     `sing.rs` to emit the `vox` notes a step early for these voices, plus a per-voice start delay
     (a countdown, no allocation).
   - `sing … consonants=` (fix 5 in vox-sibilance.md) works on this voice unchanged.
   - Klatt's open-glottis B1 modulation, and a `voice=klatt` choir (unison > 1 already works through the
     second bank).
