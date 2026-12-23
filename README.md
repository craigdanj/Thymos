# Thymos

A guitar amp, cabinet and effects rack, as a desktop app and a **CLAP, VST3,
LV2 and AU plugin**. Audio and plugin formats come from
[Ichos](https://github.com/craigdanj/Ichos). The interface is drawn on the
GPU with Ichos's Vello widgets, on the chroma-metallic skin (`src/editor.rs`);
where the GPU can't be used, or with `ICHOS_GUI=egui`, a **crug** editor
opens instead (`src/editor_egui.rs`). The window is resizable: drag its
corner and the whole panel scales to fit, keeping its shape, down to 75% of
its full size.

Thymos expects to sit next to its two libraries:

```
projects/
├── Ichos/
├── crug/
└── thymos/   ← this folder
```

```sh
cargo run --release                     # the standalone app
cargo run --release -- --list-devices   # pick your audio interface
cargo run --release -- --input "My Interface" --output "My Interface" --buffer 64
cargo test                              # DSP and plugin tests
cargo test editor_snapshot -- --ignored # draw the editor to target/thymos-editor.png
cargo ichos bundle thymos --release --format clap,vst3,lv2,au   # plugins, in target/bundled
cargo ichos install thymos --release   # bundle and copy to your plugin folders
```

> The standalone app plays the default input through the amp. On a laptop
> that's the built-in microphone, which howls through the speakers: choose
> your audio interface with `--input`, or wear headphones.

## Signal chain

```
guitar ─► input ─► gate ─► amp (4× oversampled) ─► cab A/B ─► low/high cut ─► delay ─► reverb ─► output
            └─► tuner                                   (mono)        ──►        (stereo)
```

| Stage | What it does | Where |
|---|---|---|
| **Input** | Picks the guitar's channel (L, R or both) and sets the level | `src/lib.rs` |
| **Gate** | Peak detector with hysteresis, hold and release, ahead of the amp | Ichos's `Gate`, set up in `src/dsp/mod.rs` |
| **Preamp** | 1–3 triode-style gain stages (Clean, Crunch, Lead), each with a coupling high-pass, biased asymmetric tanh and a Miller low-pass. Lead tightens the low end between stages | `src/dsp/amp.rs` |
| **Tone stack** | The '59 Bassman bass/mid/treble circuit's own transfer function (Yeh & Smith, DAFx 2006), so the knobs interact like the real thing | `src/dsp/tonestack.rs` |
| **Power amp** | Push-pull saturation with supply **sag**, then presence and resonance | `src/dsp/amp.rs` |
| **Cabinet** | Two IR slots blended equal-power: built-in 4x12, 2x12 and 1x12, or your own WAV/FLAC IRs (loaded on a worker thread, crossfaded in, saved with the project) | `src/dsp/cab.rs` |
| **Delay** | Stereo or ping-pong, darkening repeats, gliding time, free or synced to the host's tempo | Ichos's `StereoDelay` |
| **Reverb** | Ichos's algorithmic reverb | `src/lib.rs` |
| **Tuner** | YIN pitch detection on the editor's thread, fed from the input | Ichos's `PitchDetector`, set up in `src/dsp/tuner.rs` |

Only the amp runs oversampled (4×, minimum-phase, a few samples of latency
reported to the host); the cabinet and effects run at the host's rate.

## Where things are

- `src/params.rs`: every parameter. Ids are saved in projects and presets:
  never rename one after release.
- `src/editor.rs`: the interface, drawn with Ichos's Vello widgets and
  scaled to the window's size.
- `src/editor_egui.rs`: the crug interface for when the GPU can't be used,
  and helpers that bind crug knobs, switches and segmented controls to Ichos
  parameters (automation gestures, MIDI learn).
- `presets/`: factory presets, built in with `include_str!`.
- `tests/plugin.rs`: offline renders: presets, every voicing and cabinet,
  the gate, latency, delay. Debug builds also fail if `process` allocates.

## Next

- NAM (Neural Amp Modeler) capture loading.
- Pedals before the amp (overdrive, fuzz, compressor) and a reorderable chain.
- Low-latency mode, stereo/dual-amp mode, a looper in the standalone app.
