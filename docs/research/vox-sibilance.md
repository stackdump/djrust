# Why a sung "s" sounds like a cymbal, and how to fix it

Branch `vox-sibilance-research` (djrust, from `22433d7`, the rev BeatScript pins). This is research, not
yet a release. Nothing here is pushed, merged or deployed.

**The problem.** Matt makes acid hardfloor at 140 BPM with halftime drops. In a vocal there, "sa sa sa"
(voice=robot) reads as a crash or an open hat. BeatScript's `listen` gives the energy above 6 kHz: the
robot's "s" sits at −34 dB, about as loud as the open hats (−30). A vowel alone sits at −84 dB and a "k"
at −78. Talkbox @feel_the_bass was at −28 dB.

**Root cause, in one sentence.** Every fricative's noise is plain white noise. It is high-passed at
≈5 kHz with no top, so it is flat all the way to 24 kHz. It has a 10 ms attack and a flat top lasting
90–100 ms, about one 16th at 140 BPM. It is added after the vocal tract at a fixed level, and then the
preset's makeup gain multiplies it again (talkbox ×8, android ×4.5). That is, in spectrum, envelope and
level, a hi-hat or a crash.

**Recommended first fix.** Do the cheap DSP fix in `src/fx/formant.rs` (stages 1–3 below, about
60 lines). Ship it as a djrust bump that BeatScript pins. Robot "sa" drops from −33.2 to −41.0 dB above
6 kHz. Talkbox @feel_the_bass drops from −26.1 to −46.8 dB. Vowels and stops are unchanged.

---

## 1. Where the voice is made

- **BeatScript** (`stackdump/beatscript`, `crates/djlive/src/sing.rs`) turns a `sing "…" on melody
  voice=robot` line into sung parts:
  - **`vox`**: one note per syllable. Its syllable code (onset, vowel, glide, coda) is packed into the
    hit.
  - **`voxc`**: the cluster consonants. These are consonants that are neither a syllable's onset nor
    its coda (the *s t* of "street", the *k* of "dark"). Each is struck on its own as a one-step,
    consonant-only note with no vowel (`Syllable::consonant`, velocity 90). The consonants before a
    note land one step ahead of it; the ones after land on its last step. A voxc note is all hiss or
    all burst. It gets the same noise model, so the same fix covers it.
  - The instrument is `voice-<preset>`.
- **djrust** (`stackdump/djrust`, pinned by rev in BeatScript's `Cargo.toml`) synthesizes it:
  - `src/wave/instruments.rs` maps `voice-*` to the formant engine.
  - `src/wave/runner.rs` (`FormantLane`, `NoteGate`) strikes, holds and releases each sung note. It
    holds for at least 90 ms (`NUCLEUS_MS`) and releases with a 30 ms time constant.
  - `src/fx/formant.rs` is the voice itself (`FormantVoice::sample`):
    - a source (saw, pulse or Rosenberg glottal; unison copies),
    - a 5-formant cascade or parallel resonator bank,
    - and the onset and coda table (`Onset::shape`).
  - The same voice is the vocoder's carrier (`src/host/deck/vocoder.rs`, `FormantSynth`). The browser
    runs the same Rust compiled to WASM, so one fix covers the site, the offline render, `listen` and
    the apps.
- **The presets** (`PRESETS`):
  - robot: one saw, cascade.
  - robot-choir: 4 saws.
  - android: a pulse through parallel formants, `level` 4.5.
  - choir-aah / choir-ooh / soprano / bass-choir: 4–6 glottal voices.
  - talkbox: a saw through sharp parallel formants, `level` 8.

### How each consonant was made (before)

| class | consonants | how |
|---|---|---|
| voiceless fricative | s, sh, f, th | white noise into one RBJ **high-pass** (Q 0.7) at `fric_hz` (s 5 kHz, sh 2.6, f 6.5, th 7). Level `fricative` (s 0.5, sh 0.55, f 0.3, th 0.16). Linear 10 ms rise, flat until voicing at `gap_ms` (s 90 ms, sh 100), then a 15 ms fall. **Outside the tract.** |
| voiced fricative | z, zh, v, dh | the same noise, quieter, over a "voice bar" (the buzz at 0.55) |
| affricate | ch, j | a band-passed burst first, then the fricative noise |
| stop | p t k / b d g | a 12 ms band-passed burst (Q 1.2) at `burst_hz`, then for p t k aspiration (noise **through** the formants) until voicing |
| h | h | aspiration through the formants only |
| coda | the same consonants | the hiss or burst, after the vowel closes. A fricative coda lasted 85 ms |

`sample()` ended with `y * p.level`, where `y` already included the burst and the hiss.

### Why "s" reads as a crash

1. **Spectrum.** A high-pass at 5 kHz on white noise passes everything from 5 to 24 kHz, flat. The
   probe (below) puts **78 % of an "s"'s energy above 10 kHz** (−1.1 dB) and 93 % above 6 kHz.
   - A real /s/ is a band that peaks around 4.5–7 kHz and falls off above it. Jongman, Wayland &
     Wong measured its spectral peak at 6.9 kHz; Klatt's 1980 synthesizer excites only its 6th
     parallel formant (F6 ≈ 4.9 kHz, at a 10 kHz rate); STK's "sss" puts its resonators at 5.3 and
     7.2 kHz.
   - Flat noise to Nyquist is exactly what a cymbal or an open hat puts out.
2. **Envelope.** A 10 ms linear attack into a flat 80 ms plateau, then a fast fall: a struck metal
   envelope. At 140 BPM a 16th is 107 ms. A 105 ms "s" before its vowel fills almost the whole 16th,
   so each "sa" on 16ths is a hat hit with a little vowel after it.
3. **Level.**
   - For the robot (level 1), the "s" window sat 6.5 dB under its vowel; Jongman et al. measured
     an English /s/ about 10 dB under its vowel.
   - For the presets with a makeup gain the noise was multiplied too. Talkbox "s" was **+9.1 dB over
     its own vowel**, android +2.4 dB.
   - The glottal choirs have quiet vowels (the glottal source is scaled 0.1), so their "s" sat only
     1.5 dB under the vowel (choir-aah) or 2.2 dB over it (bass-choir).
4. **Timing (a side effect).** Voicing waits for `gap_ms`, so the vowel of "sa" landed 90 ms after the
   step: the vowel lags and the hiss sits on the beat. In a 16th-note acid groove, a hiss on the
   beat *is* the hat's job.

---

## 2. The state of the art that we can reuse

**Main directive: only public sources whose licenses allow reuse.** Each license below was checked
against the source's own LICENSE file or page on 2026-12-01. Facts and parameter values from papers
can be cited; code is reused only where the license allows it in this MIT project.

| source | license | reuse here | what is useful |
|---|---|---|---|
| Klatt 1980, "Software for a cascade/parallel formant synthesizer", JASA 67(3):971–995, doi:10.1121/1.383940 | paper © ASA | method and parameters: yes. Code listing: reference only | **Frication goes through a parallel branch.** The noise is near-Gaussian, low-passed at −6 dB/oct, and at 50 % modulated pitch-synchronously when voiced. Table III, before front vowels: **/s/ = A6 only** (F6 ≈ 4.9 kHz, B6 = 1000 Hz). **/ʃ/ = A3 57, A4 48, A5 48, A6 46 dB.** **/f/ = the bypass only** (flat, weak). /θ/ = A6 28, bypass 48. |
| Klatt & Klatt 1990 (KLSYN88), JASA 87(2):820–857, doi:10.1121/1.398894 | paper © ASA. The code was commercial (Sensimetrics); current terms unverified | reference only | voice quality (breathiness, spectral tilt) |
| [chdh/klatt-syn](https://github.com/chdh/klatt-syn) (TypeScript Klatt) | MIT | **yes** | frication noise low-passed as in Klatt, with `fricationMod` (pitch-synchronous gating). It feeds F2–F6 in parallel with alternating signs, plus the bypass. A clean model to port. Its amplitude units differ from Klatt's dB, so retune. |
| [Pink Trombone](https://dood.al/pinktrombone/) (Neil Thapen, v1.1) | MIT (header in the page source); the simplex noise in it is public domain | **yes** | a waveguide tract. Turbulence noise is band-passed (1 kHz, Q 0.5) and injected at the constriction, gated by how narrow it is. The tract shapes the hiss, which is why it never sounds like a hat. |
| [pink-trombone crate](https://github.com/lostmsu/pink-trombone) 0.2.1 (Rust port) | MIT | **yes** | a starting point for a waveguide voice in Rust. (synthie-trombone is EUPL-1.2: reference only.) |
| [STK](https://github.com/thestk/stk) `VoicForm` / `Phonemes` (Cook & Scavone) | MIT text, plus a non-binding request | **yes** | a per-phoneme table of 4 resonators `{Hz, radius, dB}` with a noise gain. **sss:** 2000/−15, 5257/−3, 7171/0. **shh:** 2693/0, 4000/−10, 6123/−10, 7755/−18. **fff:** 1000/0, 2800/−10, 7425/0, 8140/0. |
| Jongman, Wayland & Wong, JASA 108(3):1252–1263 (2000), doi:10.1121/1.1288413; figures from their 1998 working paper ([Zenodo 3733338](https://zenodo.org/records/3733338)) | facts are citable (the PDF is "other-nc") | facts | **Spectral peaks:** /s,z/ 6.9 kHz, /ʃ,ʒ/ 3.7 kHz, /f,v/ 7.7 kHz, /θ,ð/ 7.5 kHz. **Noise minus vowel:** s −10 dB, ʃ −9, f −17, θ −18. Voiced fricatives about 5 dB under voiceless. **Duration:** sibilants ~150 ms in careful speech (sung on 16ths at 140 BPM they must be shorter). Heinz & Stevens 1961: a peak under 3 kHz reads as ʃ, 4.5–6.5 kHz as s, over 6.5 kHz as f/θ. |
| [Airwindows DeEss](https://github.com/airwindows/airwindows/blob/master/plugins/LinuxVST/src/DeEss/DeEssProc.cpp) | MIT | **yes** | a small de-esser: a second-difference "sense" detector, fast attack and slow recovery, crossfading toward a low-passed copy |
| De-essing in general ([Wikipedia "De-essing"](https://en.wikipedia.org/wiki/De-essing)) | CC BY-SA text | the idea only | a split band (4–10 kHz), cut only above a threshold |
| [WORLD](https://github.com/mmorise/World) vocoder | BSD-3-Clause | yes | periodic and aperiodic excitation mixed per band. Useful if we ever resynthesize recorded vocals. |
| [Flite](https://github.com/festvox/flite) / [Festival](https://github.com/festvox/festival) | MIT-Festival (keep the notice) | yes, with the notice | concatenative: fricatives come from recordings, so there is no noise model to lift. Per-voice licenses unverified. |
| [LPCNet](https://github.com/xiph/LPCNet) | BSD-3-Clause | yes, but it needs trained weights | a neural vocoder: too big, and needs data |
| Sinsy (Modified BSD), [NNSVS](https://github.com/nnsvs/nnsvs) (MIT), DiffSinger (MIT / Apache-2.0) | code permissive; **datasets restricted** (Opencpop CC BY-NC-ND; other singing datasets unverified) | code yes, voices **no** | learned singing. The data is the blocker, and the sizes do not fit the browser engine. |
| [espeak-ng](https://github.com/espeak-ng/espeak-ng) (its Klatt `klatt.c`) | GPL-3.0-or-later | **reference only** | — |
| [MBROLA](https://github.com/numediart/MBROLA) | AGPL-3.0 code; voices non-commercial | **no** | — |
| SAM (Software Automatic Mouth) and its JS ports | no license (abandonware, holder SoftVoice) | **no** | — |

What the reusable sources agree on:

- A sibilant is a **band**: s around 5–7 kHz, sh around 2.5–4 kHz.
- f and th are **weak and flat**, so they take the bypass, not a peak.
- The noise sits **9–18 dB under the vowel**.
- It is often **shaped by the tract or by resonators** rather than by one fixed filter.
- When voiced, it is **pitch-modulated**.

---

## 3. Fixes, cheapest first

| # | fix | cost | expected effect | status |
|---|---|---|---|---|
| 1 | Take the hiss and burst out from under the preset's makeup `level` (`y * level + hiss`) | ~10 lines | talkbox and android sibilants −8 to −15 dB; robot and choirs unchanged | **done, commit af58609** |
| 2 | Band-limit the sibilant: high-pass at 0.8× and low-pass at 1.7× `fric_hz` (s 4–8.5 kHz, sh 2.1–4.4 kHz, f 5.2–11 kHz) | ~20 lines | the "s" moves out of cymbal range: the share of its energy above 10 kHz goes from −1.1 dB to −7.4 dB (78 % → 18 %); sh's goes to −16.4 dB | **done, 8f91f48** |
| 3 | Envelope and duration: a smooth 20 ms rise, a 25 ms fall that crosses into voicing, and shorter gaps (s 90→60 ms, sh 100→70, ch 100→75, f/z 70→55; fricative codas 85→65 ms) | ~25 lines | no more flat-topped burst; the vowel lands 30 ms nearer the beat; "sa" −4.7 dB more above 6 kHz | **done, 29806d9** |
| 4 | Per-voice consonant gain, `VoiceParams.consonants` (default 1). The choirs are set to 0.45–0.8 so an "s" stays ~12 dB under their quieter glottal vowel. sh/zh/ch/j/dh are raised ~3 dB to make up for their narrower band. | ~40 lines | every preset's "s" ends 12–18 dB under its vowel (it was −6.5 to +9.1) | **done, 7675487** |
| 5 | **A BeatScript knob:** `sing "…" on melody voice=robot consonants=0.5` (or a shorter `sib=`), mapped to `VoiceParams.consonants`. The program's CID changes only when the knob is used. | a parser param, canonical form, docs and a lane setter in djrust, plus the browser path; ~1 day | Matt turns the hiss down (or up, for a spitty MC) per line | proposed |
| 6 | A de-esser on `vox`/`voxc` lanes: a split band at 4–10 kHz with a threshold, or a port of Airwindows DeEss (MIT) | ~80 lines of DSP plus a lane hook | catches what is left when a voice is pushed hard (drive, the master's limiter) | proposed |
| 7 | **Consonant pre-roll:** strike an onset fricative `gap_ms` early, so the vowel lands on the step, as singers do | runner and scheduling change, ~1–2 days | tighter on the beat; the hiss no longer sits on the downbeat where the hats are | proposed |
| 8 | **Klatt-style parallel frication:** route the noise through the voice's own F2–F6 resonators with Klatt's Table III amplitudes (s = A6; sh = A3–A6; f/th = bypass), with pitch-synchronous modulation for z/v/zh. Port the noise path from klatt-syn (MIT). | ~2–3 days | consonants that follow the vowel and the formant shift (a soprano's s is brighter, a bass's darker): natural, not pasted on | proposed |

### Larger upgrades for rave vocals

- **A vocoder voice.** djrust already has a channel vocoder (`src/fx/vocoder.rs`) whose carrier is
  this formant voice. A `voice=vocoder` preset would do the opposite: use the acid lane's own saw as
  the **carrier** and the formant voice as the modulator. That is the classic rave/robot sound, and
  the vocal sits in the same harmonics as the 303. As in hardware vocoders, sibilants go through an
  "unvoiced" band: band-passed noise gated by the modulator's 4–8 kHz energy, kept low.
- **A true talkbox.** The talkbox preset is a saw through sharp parallel formants. A real talkbox
  filters the **lead synth itself**. `voice=talkbox on acid` could run the acid lane through the
  formant bank (parallel topology, its Q) with vowels from the lyric, which would sound much more
  like a 90s hardfloor talkbox.
- **Choir.** The choirs could get:
  - formant jitter per copy, not just pitch;
  - a stereo spread of the copies (the lanes already pan per voice);
  - slower attacks for pads, and gated "stab" envelopes for hands-up chords;
  - one shared noise source for the copies (already the case, which is why the gain must be set
    against the summed vowel, not per copy).
- **Pitch glides.** Let the acid's `^` slide apply to sung notes (`FormantVoice::set_hz` exists) with
  `glide=`. Add a small scoop into long notes (start −80 to −100 cents, 40–60 ms) and keep vibrato
  for notes longer than a beat. That gives a "sung" feel for halftime drops while 16th chops stay
  robotic.
- **A waveguide voice** (later). A Pink Trombone-style tract (the MIT Rust crate is a starting point)
  as a `voice-tract` preset: turbulence injected at the constriction gives natural fricatives for
  free. It costs more CPU per voice than the formant bank.
- **Not recommended:** neural singing synthesis (DiffSinger, NNSVS, LPCNet). The code is permissive
  but the voices and datasets are not, and the models do not fit a small deterministic WASM engine.

---

## 4. Measurements

Everything was run locally on workbit:

- BeatScript `origin/main` `c66623d` built against this branch's djrust (`cargo build --config
  'patch."https://github.com/stackdump/djrust".djrust.path=…'`; nothing changed in BeatScript);
- its own `beatscript listen --section <s>` (the same analysis as the MCP `listen` tool; `high` = the
  ≥6 kHz band, dB on `rms_db`'s scale);
- `examples/vox_sib_probe.rs` (this branch), which sings each syllable on one bare voice.

The baseline is the same harness against djrust `22433d7`. It reproduces Matt's numbers: robot "s"
−33.2 dB here against −34 dB on the site.

### `listen`: vox part, ≥6 kHz band per section (dB)

The test program is `vox-sibilance-probe.btw` beside this file: 140 BPM, E minor, Matt's two-bar
melody, each section singing one syllable on 8 notes.

| section | before | stage 1 | stage 2 | stage 3 | final | change |
|---|---|---|---|---|---|---|
| robot "sa" | −33.2 | −33.2 | −36.3 | −41.0 | −41.0 | −7.8 |
| robot "sha" | −31.5 | −31.5 | −47.3 | −51.4 | −48.2 | −16.7 |
| robot "cha" | −32.2 | −32.2 | −46.5 | −49.9 | −47.1 | −14.9 |
| robot "za" | −38.8 | −38.8 | −41.5 | −44.9 | −44.9 | −6.1 |
| robot "fa" | −40.1 | −40.1 | −40.9 | −44.3 | −44.3 | −4.2 |
| robot "as" (coda) | −34.3 | −33.9 | −37.1 | −40.4 | −40.4 | −6.1 |
| robot "ka" | −69.9 | −69.9 | −69.9 | −70.0 | −70.0 | −0.1 |
| robot "ta" | −68.1 | −68.1 | −68.1 | −68.1 | −68.1 | 0.0 |
| robot "ha" | −71.6 | −71.6 | −71.8 | −71.9 | −71.9 | −0.3 |
| robot-choir "sa" | −33.1 | −33.1 | −36.2 | −41.1 | −41.1 | −8.0 |
| talkbox "sa" | −22.7 | −30.4 | −33.3 | −37.9 | −37.9 | −15.2 |
| android "sa" | −22.9 | −29.0 | −32.2 | −36.2 | −36.2 | −13.3 |
| robot "acid in the dark / take me high-er" | −40.3 | −40.3 | −43.5 | −47.6 | −47.3 | −7.0 |
| talkbox @feel_the_bass | −26.1 | −41.6 | −43.9 | −47.0 | −46.8 | −20.7 |
| android @hands_up | −46.9 | −59.1 | −59.1 | −59.1 | −59.1 | −12.2 |

Vowel-only sections stay at −65 to −87 dB. The vox part's RMS, LUFS and mid band are unchanged within
0.5 dB, so the vowel is untouched and the lane's loudness is unchanged.

### Matt's own test program (`z4EBG9iziBgufxJpUcZcfjm9NPfawqeKnSY5sRPaHpDEY5e8qWu`), the vox part's ≥6 kHz band

| section | before | after |
|---|---|---|
| t2_original, "acid in the dark / take me high-er" | −40.3 | −47.4 |
| t3_s, "/s aa/" ×7 | **−33.2** | **−41.0** |
| t4_k, "/k aa/" ×7 | −69.9 | −70.0 |
| t5_soft | −60.6 | −58.6 (dh is up from 0.10 to 0.2; still far down) |

Renders of the whole 10 bars, before and after, are WAV files on workbit (not in git):
`~/Workspace/.wt-vox/audio/vox-sk-test-before.wav` and `vox-sk-test-after.wav`.

### Probe: one bare voice, E4, 48 kHz (`cargo run --release --example vox_sib_probe`)

Columns:

- **cons vs vowel**: the RMS of the consonant window (2–45 ms) minus the settled vowel's RMS
  (200–350 ms). Jongman et al. put /s/ at −10 dB, /ʃ/ at −9 and /f/ at −17.
- **>6k / >10k**: the share of the consonant window's energy above that frequency, in dB (0 = all of
  it).

| voice | syl | before: vs vowel | before: >10k | after: vs vowel | after: >6k | after: >10k |
|---|---|---|---|---|---|---|
| robot | sa | −6.5 | −1.1 | −13.8 | −2.3 | −7.4 |
| robot | sha | −5.1 | −1.7 | −11.9 | −8.3 | −16.4 |
| robot | fa | −11.3 | −0.9 | −17.2 | −1.0 | −4.5 |
| talkbox | sa | **+9.1** | −1.1 | −16.2 | −2.3 | −7.4 |
| talkbox | sha | **+10.5** | −1.7 | −14.3 | −8.3 | −16.4 |
| android | sa | +2.4 | −1.1 | −18.0 | −2.3 | −7.4 |
| choir-aah | sa | −1.5 | −1.2 | −11.8 | −2.3 | −7.4 |
| bass-choir | sa | +2.2 | −1.2 | −11.9 | −2.3 | −7.4 |
| robot | ka | −22.3 | −19.8 | −22.3 | −14.1 | −19.8 |

### Tests

- `cargo test --lib` (djrust): 382 passed.
  - One test changed: `every_consonant_alone_sounds_as_its_class` had a zero-crossing bar (> 0.3 for
    s/sh/f/th) that only white noise above 5 kHz meets. A 2.1–4.4 kHz "sh" crosses about 0.18 times a
    sample. The bars are now 0.15 for voiceless fricatives and 0.06 for voiced (or energy over
    3 kHz for the weak dh).
- `tests/voice.rs` (djrust): 9 passed.
- BeatScript `vocal_distinct` and `djlive ext_sing`, against this branch: 10 and 33 passed.
- Full `cargo test` (djrust, all 247 test binaries): all pass. On the first run `insert_fx_rt::toggling_inserts_while_rendering_allocates_nothing_and_never_underruns` failed once while a release build was using every core. It is a real-time underrun test that never touches the formant voice. Alone, it passed 3 times out of 3, and the whole suite passed on the rerun.

## 5. To land it (not done here)

1. Review and merge `vox-sibilance-research` into djrust. Then bump BeatScript's pinned `djrust` /
   `djrust-wallet` rev (both, equal) and `cargo update -p djrust -p djrust-wallet`.
2. Re-bless any BeatScript render goldens and `tools/listen` goldens that include sung parts: the
   audio of every program with a fricative changes, though no CID does.
3. Rebuild the browser WASM and deploy BeatScript as usual.
4. Then do fix 5 (`consonants=` on `sing`) and fix 7 (pre-roll) as separate changes.
