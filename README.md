# ARRAY

![The editor](docs/media/glass-mod.png)

ARRAY is an audio effect that puts up to 16 cursors on a pad and gives each one its own voice: a string, a filter band, a tape head, a grain, a partial or a point in a room. Three slots run one engine each. Two delay-aligned paths, a modulation graph with a separate value for every cursor, and a 4x4 grid of scenes to move between hold them together.

It is built as CLAP, VST3 and, on macOS, Audio Unit. One binary holds two plugins: **Array**, an audio effect with a sidechain, and **Array MIDI**, the same effect for hosts that only send notes to plugins that ask for them.

| Engine | A cursor is | X, Y, Z |
| --- | --- | --- |
| CHISEL | a filter band, minimum-phase or linear-phase | pitch, width, gain |
| RESON | a tuned waveguide that can ring for ever | pitch, decay, gain |
| LORIS | a partial of a vocoder, or of a sine and noise model | pitch, noise, gain |
| GRAIN | one of 8 grain heads | delay, shift, gain |
| TAPE | one of 32 playback heads on a varispeed tape | delay, cutoff, gain |
| SPACE/FOLD | a moving source in a room, through a wavefolder | distance, azimuth, drive |

## Using it

- **Pad:** click adds a cursor and double-click removes it. Drag moves the selection, and dragging over empty space selects. The wheel turns the third axis. Shift is fine, and Alt keeps to one axis. In GRAIN, right-click freezes a cursor.
- **Modulation:** drag a pill (M1, AGITATE, PEAK, AMP, FLUX and so on) onto a knob, an axis or a cursor. Dropping it again adds another copy. The box under the knobs shows what drives the control you last touched.
- **Typed values:** double-click a knob or an axis. `440 Hz` or `-6 dB` sets a value, and `=` starts an expression.
- **RND** moves everything that isn't locked. Right-click a knob to lock it.
- **GRID:** click an empty cell to store the scene and a full one to go there. Shift-click overwrites, Alt-click clears. Sixteen MIDI notes can recall cells too (SETUP, GRID NOTES).
- **CAPTURE** freezes the last 30 seconds of output. A slot with SOURCE set to RESAMPLE plays it, it is saved with the project, and the GRID page exports it as WAV.

### Expressions

`= f0 + spread(i) * 0.12 * m1`

| | |
| --- | --- |
| Modulators | `m1`..`m4`, `ag1`..`ag4`, `pk1`..`pk4`, `a1`..`a64` (the host's AUTO lanes) |
| What is heard | `amp`, `flux`, `f0`, `conf`, `bright` |
| The played note | `vel`, `press`, `slide`, `trk` |
| Cursors | `i` runs from 0 to 1 over them, `n` is their number |
| Functions | `min`, `max`, `clamp(x, lo, hi)`, `sin`, `abs`, `spread(i)`, `quant(x, steps)`, `slew(x, up_ms, down_ms)`, `sah(x, trigger)` |

A modulator can only be driven by those before it: EXTRACT, then CONTROL, AGITATE and PEAK.

## Building

You need a current Rust toolchain. On Linux you also need the packages listed in [ci.yml](.github/workflows/ci.yml).

```sh
cargo xtask bundle array --release
```

The plugins land in `target/bundled`.

```sh
cargo test --workspace                                # debug builds abort if the audio thread allocates
cargo run --example snapshot -- target/snapshots 2    # every page as a PNG, without a window
cargo run --release --example demos -- target/demos   # what the factory presets do to a few phrases, as WAV files
cargo run --example window                            # the real editor in a small CLAP host (Linux, X11)
```

## How it is put together

| | |
| --- | --- |
| `src/dsp` | The processor. It knows nothing of hosts or windows. `engines` has the six engines, `topology` the routes, `mod_dag` the modulators, `expr_vm` the expressions |
| `src/params.rs` | The host's parameters: a fixed tree of 128 |
| `src/state.rs` | What a project and a preset file hold |
| `src/shared.rs` | The exchange between editor and audio thread: triple buffers and atomics, no locks on the audio side |
| `src/ui` | The editor, on [zerosize-ui](https://github.com/zerosize-audio/ui) |

Everything the audio thread needs is allocated before processing starts. The latency depends only on the regime chosen in SETUP, never on the engines, so changing an engine doesn't make the host re-align its tracks.

## Where it differs from the design document

- It uses [nice-plug](https://crates.io/crates/nice-plug), the maintained successor of nih-plug, because the current zerosize-ui is built for it.
- A path has one spectral stage. In the 2048-sample regime the first slot of a path that wants it gets it, and later ones use their direct form. The feedback loop and the B side of CROSS EXCITE never do.
- CHISEL's Slope and Flip apply to the linear-phase form only.
- After a crossfade the outgoing voice stops when the fade ends. It does not ring on to -96 dB.
- The capture leaves through a file dialog. The editor's windowing layer cannot start a drag to the host.
- A cell recalled by a MIDI note reaches the host's parameters only while the editor is open. The sound changes either way.
- The Audio Unit has not been run yet. CI builds it and runs Apple's validation.

## License

MIT or Apache-2.0, at your option.
