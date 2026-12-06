# Why the sung Klatt voices ring, and `tract_damping`

Branch `feat/klatt-voice` (djrust), on top of 624d515. Matt listened to
`~/Workspace/vox-ab/klatt/klatt-voice-ab.wav` on 2026-12-06: "the singing voice still has too much ring". He did not
say which voice, so all four in that file were measured: robot, talkbox, klatt and klatt-robot. Nothing here is
merged or deployed.

**In one sentence:** the formants are too narrow for a voice whose excitation never loses energy into the glottis.
The Klatt path used the vowel table's Klatt (1980) bandwidths (80/100/130/250/300 Hz; klatt-robot × 0.6:
48/60/78/150/180 Hz), the same narrow end of the measured range at every pitch, with no open-phase loss. So each
formant keeps ringing for 5-18 pitch periods. The harmonic that lands on a formant stands 12-21 dB over its
neighbours, and the tract keeps sounding for 20 ms or more after a coda has stopped the voice.

**The fix:** one parameter, `VoiceParams::tract_damping` (0..3; presets `klatt` and `klatt-robot` now 0.7, "medium"),
read only by the Klatt path. 0 renders bit for bit as 624d515. The A/B is in `~/Workspace/vox-ab/klatt-ring/`.

## 1. Measurements: what rings, and what does not

All measured on workbit with `examples/klatt_ring.rs` (this branch): one bare voice at 48 kHz, no program, no
effects. Vowels a, e, i, o, ah at E3, B3, E4, B4, E5 and A5 were held 520 ms, with vibrato, spring, scoop and drift
off so the harmonics stand still. The window is 300-500 ms.

- **prom**: how far the harmonic nearest F3, F4 and F5 stands over the harmonics two either side of it, in dB
  (mean of the three). **promHi**: the same at E5 and A5 only.
- **sustain / f1sus**: the period-folded energy of the 2-6 kHz band (and of 200-1000 Hz, F1's): the quietest
  quarter of the pitch period against the loudest, in dB. A damped tract falls between glottal pulses. A ringing
  one does not.
- **2-4k**: that band's level against 60 Hz-2 kHz, in dB (the "singer's formant" region, where ring is heard).
- **coda 20-25 ms**: on `a.t`, the level 20-25 ms after the coda begins, against the vowel, in dB.

### Before (624d515), means over 6 pitches × 5 vowels

| voice | prom | promHi | sustain | f1sus | 2-4k | coda 20-25 ms |
|---|---|---|---|---|---|---|
| robot | 12.7 | 19.7 | −17.0 | −14.1 | −20.5 | −28.5 |
| talkbox | 8.3 | 10.9 | −17.2 | −14.1 | −20.5 | −21.2 |
| klatt | 12.1 | 18.5 | −15.9 | −14.0 | −25.1 | −26.1 |
| klatt-robot | **14.5** | **21.3** | **−14.9** | −13.7 | **−17.7** | **−19.2** |

The bandwidths behind them ("a" at E4: F1-F5 at 770/1040/2440/3300/3750 Hz; T60 = 6.91 / πB):

| voice | B1..B5 (Hz) | Q1..Q5 | T60 (ms) | F3's ring in E4 periods (E5) |
|---|---|---|---|---|
| klatt | 80 100 130 250 300 | 9.6 10.4 18.8 13.2 12.5 | 27 22 17 9 7 | 5.6 (11) |
| klatt-robot | 48 60 78 150 180 | 16 17 31 22 21 | 46 37 28 15 12 | 9.3 (19) |

### The candidates, one by one

- **Formant bandwidths too narrow (F3-F6 in the cascade). Yes, for all four.** robot uses the same table and
  bandwidths as klatt and measures the same (prom 12.7 against 12.1). klatt-robot halves the margin again
  (Q3 = 31).
- **A harmonic landing on a narrow formant. Yes, worst on high notes.** promHi is 18-21 dB on robot, klatt and
  klatt-robot (up to 37 dB for "i" at A5): once harmonics are 660-880 Hz apart, the single one on a 78-130 Hz-wide
  peak is a whistle. klatt's vibrato (32 cents) sweeps it across the peak, so it also wobbles.
- **Resonators ringing past note-off or across consonants. Partly.** The runner's 30 ms release gates the output,
  so a held vowel's note-off is bounded. A coda is not: voicing stops in 15 ms, and the tract then rings on its own
  bandwidths. klatt-robot is still −19 dB 20-25 ms into the coda (klatt −26).
- **Fixed formants with no jitter or aspiration. Contributes, not the cause.** klatt has drift 3 cents and breath
  0.04. klatt-robot has neither, and it rings most, but its bandwidths alone account for that.
- **The frication branch's resonators ringing as a tone. No.** The 1-6 kHz spectral crest of the aspiration after
  "k" is 12.9 (klatt) and 14.1-14.5 (klatt-robot), against robot's 13.4 and talkbox's 13.2. The parallel branch's
  bandwidths are at least 200 Hz (F6: 1.4-2.5 kHz), so its T60 is at most 11 ms.
- **Program effects. Present, shared, not the ring.** The A/B program has no `reverb`/`delay` lines, but a BeatScript
  render runs djrust's full musicality (`WaveOptions::extended`, `Fixes::ALL`). Its `SPACE` fix sends every tonal
  melody lane, and so the sung lane, to the room (`data/targets.json`: `space.sends.tonal` 0.3, room 1.5 s, wet 0.3).
  In both A/B files, the floor between notes is only 19-21 dB under the notes' 95th percentile, in every section and
  at every damping, where a dry voice falls past −60 dB. It is the same for all four voices and unchanged by the voice
  fix. The ring is in the dry voice: every number above is from a bare voice with no program at all.

### The cause, per voice

| voice | cause |
|---|---|
| **klatt-robot** | The worst. Bandwidths × 0.6 (Q up to 31, F3 rings 9 periods at E4) under the pressed Rd 0.45 LF source, which puts more energy into 2-4 kHz than any other voice (−17.7 dB: +2.8 over robot, +7.4 over klatt). Bright, narrow peaks: a metallic ring. Its coda tail is the slowest. |
| **klatt** | Klatt-1980 bandwidths with no open-phase loss: F3 rings 5.6 periods at E4 and 11 at E5, F1 rings through the whole period (−14 dB), and high notes put a lone harmonic on a peak (promHi 18.5). Its source is dark (2-4k −25.1), so its ring is the sharpness of the peaks, not brightness. The vibrato makes the high-note whistle wobble. |
| **robot** (not changed) | The same table and bandwidths through a saw: prom 12.7, promHi 19.7, as much ring as klatt had. This is the shared ring the "still" points at. |
| **talkbox** (not changed) | Parallel formants, each normalized to its peak: the least prominence (8.3), but a slow coda tail (−21 dB) and the same room send. |

## 2. The fix: `tract_damping`

`VoiceParams::tract_damping` (serde default 0; every non-Klatt voice ignores it), in `fx::klatt` and
`FormantVoice::retune_klatt` / `sample_klatt`:

1. **Losses that grow with frequency.** Bk × (1 + d·wk), with w = 0.35, 0.6, 1, 1, 1.2 for F1..F5. Measured tracts
   have F1 at 50-100 Hz with the glottis closed, F3 at 150-250 and F4/F5 at 250-500 (Hawks & Miller 1995; Fant
   1972). Klatt's defaults sit at the narrow end of each.
2. **A pitch floor.** F2 is kept at least 0.4·d·F0 wide, and F3 and up 0.8·d·F0, so the harmonic on a high note's
   formant no longer stands alone.
3. **Open-phase F1 damping** (Klatt & Klatt 1990's open-glottis B1; Fant's source-tract interaction). F1 switches to
   coefficients B1 + 180·d Hz wide from the LF cycle's opening to its closing instant `te`. The two coefficient
   sets are tuned at control rate, and the switch costs three stores per transition. It and F1's share of (1) fade out
   as F1 tracking lifts F1 onto a high note's first harmonic (that tuning is there to carry), so **the high-note gain
   is kept**.
4. **Faster damping into a coda.** Every bandwidth × (1 + 2·d·closure) as voicing closes, so the tract stops when
   the voice does.
5. **Level held.** The cascade's norm stays on F1's undamped width, and `damping_makeup(d, f0)` (fitted with
   `--sweep`) gives back what the wider peaks take. "a" at E4 and "ee" at A5 stay within 0.5 dB from light to heavy.

The fix is deterministic and allocation-free: two `[f64; 6]` and two `bool` in the pooled `KlattState`, no new
transcendental per sample, `no_std` / `libm`. The switch is skipped for the parallel topology. The s fix is untouched:
the frication branch's resonators keep their own bandwidths.

### After: the strengths (`examples/klatt_ring.rs --sweep`)

| voice | damping | prom | promHi | sustain | f1sus | 2-4k | E4 "a" dB | A5 "ee" dB | coda 20-25 ms |
|---|---|---|---|---|---|---|---|---|---|
| klatt | 0 (was) | 12.1 | 18.5 | −15.9 | −14.0 | −25.1 | −5.1 | −6.8 | −26.1 |
| klatt | 0.35 light | 11.1 | 17.0 | −16.3 | −14.8 | −25.1 | −4.9 | −6.8 | −58.8 |
| klatt | **0.7 medium** | **9.7** | **15.1** | **−17.3** | **−16.0** | −25.3 | −5.1 | −6.7 | **−72.0** |
| klatt | 1.2 heavy | 7.7 | 11.7 | −18.2 | −17.0 | −25.8 | −5.4 | −6.5 | −73.3 |
| klatt | 3.0 extreme | 2.8 | 3.8 | −20.5 | −17.1 | −27.4 | −8.1 | −5.0 | −72.6 |
| klatt-robot | 0 (was) | 14.5 | 21.3 | −14.9 | −13.7 | −17.7 | −3.3 | −7.4 | −19.2 |
| klatt-robot | 0.35 light | 13.3 | 20.1 | −14.8 | −13.9 | −18.2 | −2.9 | −7.4 | −43.6 |
| klatt-robot | **0.7 medium** | **11.5** | **17.1** | **−15.3** | −14.1 | **−19.1** | −3.0 | −7.9 | **−64.9** |
| klatt-robot | 1.2 heavy | 9.1 | 13.1 | −16.2 | −14.2 | −20.2 | −4.5 | −8.1 | −92.8 |
| klatt-robot | 3.0 extreme | 4.1 | 4.8 | −17.9 | −15.1 | −22.8 | −7.5 | −6.7 | −175.9 |

Medium's bandwidths for "a" at E4: klatt 100/142/221/425/552 Hz (open B1 226), Q3 11, F3's T60 10 ms
(3.3 periods). klatt-robot 60/92/185/255/331 Hz (open B1 186), Q3 13, F3's T60 12 ms (3.9 periods).

In the rendered phrase (BeatScript, with the room), klatt-robot's 2-4 kHz band falls from −13.9 dB to −15.1 (light),
−16.7 (medium) and −19.0 (heavy). klatt's stays at −23.8 to −23.9: its change is in the peaks' sharpness and its
tails, not in that band's level.

**Why medium.** The measurements fall steadily with damping, with no knee that would make another strength clearly
better. Medium puts every bandwidth inside the measured human range (B3 ≈ 220 Hz, B4/B5 ≈ 400-550 Hz) and takes
2.4-3 dB off the formant peaks and 4 dB off the high-note whistle. It ends the coda ring (−65 to −72 dB) and moves
neither level. Heavy reaches past that range (B5 730 Hz for klatt), and extreme is there to show the direction: dull
and muffled, with no ring at all.

## 3. Robot, talkbox and the room (not changed: proposals)

The eight pre-Klatt presets render bit for bit as before (`the_voices_before_klatt_render_bit_for_bit_as_they_did`).

- **robot** rings as klatt did (prom 12.7, promHi 19.7, coda −28.5). Proposal: let `retune()` (the non-Klatt path)
  apply `klatt::damped_bw` when `tract_damping > 0`. That gives parts 1, 2 and 4; a saw has no open phase, so not 3.
  Offer it as opt-in (a `robot-dry` preset, or a BeatScript `damping=` knob on `sing`), because changing robot's
  default changes every existing program's render.
- **talkbox**: the same coda damping (part 4) on its parallel bank would end its −21 dB tail. Its peaks are already
  the least prominent.
- **The room on sung lanes**: a `space.sends.vox` entry (for example 0.15) in `data/targets.json` would halve the
  reverb under every sung part without touching the other melody lanes. It is engine-wide, so Matt decides.

## 4. Tests

- `fx::klatt::damping_widens_the_high_formants_most_and_none_at_zero`
- `fx::formant::undamped_klatt_voices_render_as_they_did_before_the_damping`: hashes of 624d515's klatt and
  klatt-robot over nine syllables with codas.
- `fx::formant::tract_damping_takes_the_ring_out_and_leaves_the_level`: a harmonic on F3/F4/F5 drops ≥1 dB at
  medium and more at heavy; "a" at E4 and "ee" at A5 stay within 1.5 dB; the coda tail drops ≥20 dB.
- Everything else as before (the pre-Klatt hash, the s band, pre-utterance, the spring, F1 tracking).
