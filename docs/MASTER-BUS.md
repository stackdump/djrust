# The master bus

The last stages of the mix, in the engine's one render path (`host::deck::engine`), so the
native host, the WASM build in the browser, the offline render (`host::deck::offline`, which
djhost and `djctl btw render` drive) and the Android/iOS FFI all play the same samples:

```text
decks -> mix bus -> aux return -> master tricks -> master inserts -> post chain
      -> MASTER BUS: auto -> colour (tape -> tone -> noise) -> trim -> glue compressor -> loudness
                     -> EQ (low, mid, high) -> true-peak limiter
      -> master level -> meters, taps, output
```

The DSP is `fx::master_bus` (pure `libm`, allocation-free after `MasterBus::new`). The engine
side is `host::deck::master_bus`.

## Stages and defaults

| stage | setting | range | default |
|---|---|---|---|
| auto | `auto` (`"on"`, a genre, `"off"`) | see [Auto](#auto-a-finished-sound-for-a-program-that-sets-none) | **off** |
| trim | `trim` (dB) | -12 .. +12 | 0 (at rest) |
| glue compressor | `comp` (amount) | 0 .. 1, `"on"` = 0.5, `"off"` = 0 | off |
| loudness | `loudness` (LUFS target) | -30 .. -6, or `"off"` | **off** |
| EQ | `low`, `mid`, `high` (dB) | -9 .. +9 each | 0 (at rest) |
| true-peak limiter | `limit` (dBTP ceiling) | -12 .. 0, or `"off"` | **on at -1 dBTP** |
| colour: tape | `tape` (amount) | 0 .. 1, `"off"` = 0 | off |
| colour: tone | `tone` (tilt) | -1 (dark) .. 1 (bright), `"dark"` = -0.5, `"bright"` = 0.5, `"flat"` = 0 | flat |
| colour: noise | `noise` (amount) | 0 .. 1, `"off"` = 0 | off |

- **Trim** moves to each new value along a 20 ms line, so stepped values and ramps sent value
  by value have no zipper noise. It lands on the exact value it was given.
- **Glue compressor**: stereo-linked RMS detector (20 ms), 6 dB soft knee, ratio 1.5:1 to
  2.5:1 (2:1 at 0.5), 30 ms attack, and an automatic release that uses the slower of two
  envelopes (30/150 ms and 300 ms/1.5 s). It never takes off more than 1 + 3 x amount dB.
  Make-up gain is 1.5 x amount dB.
- **Loudness**: BS.1770 short-term loudness drives a slow gain toward the target. The gain
  rises over 3 s and falls over 1 s, stays within ±18 dB, and holds through passages more than
  20 LU under the target. Switched off, it glides back to unity over 0.5 s.
- **EQ** (`fx::master_eq`): the listener's EQ's three bands (`fx::listener_eq`), as a program's own setting: a low
  shelf at 250 Hz, a 1.5 octave peak at 1 kHz, a high shelf at 4 kHz, the same filters and the same range. It is after
  every stage that reacts to level, so neither the auto master nor a `comp` or a `loudness` hears it and turns it back;
  with a `loudness` target the mix ends as far from the target as the EQ takes it. The limiter after it holds the peaks,
  when it is on. A new value is reached at 150 dB a second.
- **Limiter**: the decks' lookahead true-peak limiter (`fx::limiter::PeakLimiter`). It uses
  BS.1770 4x oversampled detection, is stereo-linked, and sits 0.05 dB under the ceiling. Its
  lookahead delays the master by 84 frames (1.75 ms at 48 kHz) while it is on. Switching it
  crossfades with the dry signal over 10 ms.

### Colour: a mix's standing character

The colour stages (`fx::bus_color`) come first on the bus, before the trim, so the compressor,
the loudness stage and the limiter see what they did. They are the "smear" a cover or a tape
machine puts on a mix: always on while they are set, not a trick fired on a bar.

- **Tape**: an asymmetric soft clipper with unity small-signal gain,
  `y = (tanh(d (x + b)) - tanh(d b)) / (d (1 - tanh^2(d b)))`, drive `d = 4 tape`, bias
  `b = 0.15 tape` (even harmonics; a 10 Hz DC blocker takes the DC it leaves), then a one-pole
  lowpass from 20 kHz (tape 0) to 8 kHz (tape 1) that rounds transients. A quiet signal keeps its
  level; a 0.5 peak comes out about 1 dB down at 0.3 and 6 dB down at 1. No make-up gain.
- **Tone**: a tilt around 800 Hz, the highs up and the lows down by `4 x tone` dB each (8 dB of
  tilt at either end); below 0 also a one-pole lowpass from 20 kHz (0) to 6 kHz (-1).
- **Noise**: a hiss bed at `-84 + 48 x noise` dBFS RMS a channel (-60 at 0.5), white above a
  500 Hz highpass, the channels uncorrelated. It is a hash of the frames since the stage last
  switched on, not a random source, so every player makes the same hiss for the same lines.

Each knob glides (20 ms one-pole) and each stage crossfades itself in and out, so steps and
ramps have no zipper noise or click. At 0 a stage is bit-transparent and forgets its filters'
state, so it starts the same way on every player the next time it is set. In a stem's replay
pass (below) the tone applies (it is linear, so the parts still add up to it); the tape and the
hiss do not, so stems add up to the master less the tape's harmonics and the hiss.

### Auto: a finished sound for a program that sets none

`fx::master_auto`, first on the bus. It is off by default here: a host switches it on for a
program (BeatScript does, for every program that sets no master of its own), and nothing else
that uses the engine changes.

```text
EQ (fixed, by genre) -> low end to mono -> glue compressor (light) -> level rider (slow, bounded)
```

- **EQ**: six bands. Each moves by what the genre's tracks measure outside their target's
  tolerance, at most 3 dB. It is fixed and never listens to the track, so a track made dark on
  purpose stays dark. A genre inside its targets has a flat EQ, and so has `"on"` (no known
  genre). With today's table that is every genre: BeatScript's generator 8 makes them inside.
  It moves again only if a genre's row in the table falls outside.
- **Low end to mono**: a 12 dB/octave highpass at 120 Hz on the side signal.
- **Glue**: the bus's own compressor at 0.25, at most 1.75 dB. A `comp` of the program's own
  replaces it.
- What the program writes of tone (`tone`, `low`, `mid`, `high`) comes after the stage: it adds to the fixed EQ, and the
  glue and the rider do not hear it. The level a program ends at moves with it.
- **Rider**: one gain toward -14 LUFS, at most 6 dB either way, rising 0.25 dB/s and falling
  1 dB/s. It follows the track's loudness so far and does not hear passages more than 8 LU under
  that, so a breakdown stays down. A `loudness` of the program's own replaces it.

The peaks are the bus limiter's, at its ceiling, as before.

Settings: `auto` is `"on"`, `"off"` or a genre of `fx::master_targets::GENRES`. `auto_restart: true`
says that a new track starts: the rider forgets the one before. `auto_bypass` is the listener's
own switch: it holds the stage off whatever the program says, and `reset` leaves it alone.
The meter adds `auto_gain_db`, `auto_glue_db` and `auto_version`. `AUTO_VERSION` names the
sound: a host that caches rendered audio keys it by that.

**The targets are one table**, `fx::master_targets`: tone by band, stereo width, the width of the low
end, bass to kick, section steps, loudness and true peak, by genre, with where each number comes from.
The stage and anything that judges a mix read the same table. Change a number there, bump
`AUTO_VERSION`, and both follow.

The master level comes after the bus and can only turn the master down (it is clamped to at
most 1), so the ceiling holds at the output.

**Bypass is bit-transparent.** With every stage at rest (`MasterBusSettings::bypass()`), once
the glides have settled the bus returns without touching a sample.

## Control

- Live op `master_bus` (`Engine::apply_live_op("master_bus", …)`, `Dj.live_op` in WASM, the control
  socket): the keys `auto`, `auto_bypass`, `trim`, `comp`, `loudness`, `limit`, `tape`, `tone`, `noise`, `low`, `mid` and `high` change only
  what they name, and `reset: true` restores the defaults first (all but `auto_bypass`). It is traced into the action log and the
  journal, so a replay or an offline render plays it. When an arrangement's start differs
  from the default, the start carries it as one `master_bus` op, inside the snapshot's `post`
  group.
- `EngineConfig::master_bus` sets the starting value.
- Meter: `Engine::master_bus_mirror.meter()` (atomics, published once per block),
  `Engine::master_bus_json()`, and `Dj.master_bus()` in WASM. The meter gives the current
  reduction of each stage, the limiter's deepest reduction, the frames it limited, and the
  compressor's deepest and mean reduction.

## Not on the bus

- Stems (`Renderer::enable_stems`) are taken before the bus, as with the post chain: a stem
  is a deck's own signal, without the master's dynamics.

## Stems that add up to the limited master

An offline render that makes one pass per part (with the other parts muted) can make the
parts add up to the bussed master with the bus's gain tap, as with a deck limiter's
`GainTap`. Reach the bus with `Renderer::master_bus_mut()`. In the full mix's pass,
`set_tap(GainTap::Record)`: the bus queues the gain its auto glue and rider, trim, compressor and loudness stage
gave each sample in `tap_gains`, and its limiter queues its own in `limiter_tap_gains()`.
In each part's pass, `set_tap(GainTap::Replay)`, and feed both queues back in the same
order: the bus applies the recorded gains instead of measuring the part. The host drains or
feeds the queues between blocks. An empty queue in replay is a gain of 1.
- Anything added to the output after the engine renders (a host's own voice summed in after
  `render_block`) is not limited.
- A beats.bitwrap.io share rendered with `host::beats::render_offline` (and `render_offline`
  in the npm package) bypasses the bus. Its audio is a function of the share's CID and the
  engine version, as beats.bitwrap.io plays it, so the bus does not change it.

A setting made before the bus has run a frame starts settled, with no ramp or crossfade.
So a host that wants the bus bypassed from the first sample sets it before rendering, and a
program's first master lines apply from its first sample.

## Tests

`fx::master_bus` tests cover these properties:

- the limiter never exceeds its ceiling on hot test signals (BS.1770 true peak, plus a 16x
  windowed-sinc check on band-limited ones);
- the loudness stage converges to within 1 LU;
- the trim ramps without steps;
- bypass is bit-transparent;
- the compressor stays gentle;
- block size does not change the output;
- switching the limiter crossfades;
- parts that replay the mix's gains add up to the master (to 1e-4);
- the EQ at +9 on all three bands stays under the ceiling, is the listener's filter sample for sample, changes no sample
  at 0, and moves no gain of the stages before it.

`fx::master_auto` and `fx::master_targets` test the auto stage: off by default and transparent, level tracks
met, a breakdown kept down, the low end mono, the ceiling held at 44.1 kHz and 48 kHz, the same samples
whatever the block size, and stems that still add up.

`host::deck::master_bus` tests that the live op sets the bus and replays it.
