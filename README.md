# ARRAY

![The editor](docs/media/sound.png)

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

Everything that makes the sound is on one page, **SOUND**: the path through the three slots at the top, the slot you clicked with its pad and knobs, and along the bottom everything that can move a control. The line above the tabs says what the thing under the pointer does.

- **Path:** click a slot to work on it, and its lamp to switch it off. ROUTE rewires the three.
- **Pad:** click adds a cursor and double-click removes it. Drag moves the selection, and dragging over empty space selects. The wheel turns the third axis. Shift is fine, Alt keeps to one axis, and Ctrl or Cmd pulls the cursors after the pointer on a rubber band. In GRAIN, right-click freezes a cursor.
- **Modulation:** drag a source onto a knob, an axis or a cursor. With Ctrl or Cmd held it starts at 0 %. Or do it by clicks: ADD SOURCE under the knobs, or CONNECT TO on the MODULATION page. The list under the knobs has everything that moves the control you last touched, with its depth. Pointing at a source rings what it moves.
- **Typed values:** double-click a knob or an axis. `440 Hz` or `-6 dB` sets a value, and `=` starts a formula.
- **RANDOM** moves everything that isn't locked, as far as AMOUNT says. Right-click a knob to lock it. R over a knob changes that one alone.
- **UNDO** and REDO (Ctrl or Cmd with Z, and with Shift) go back through a hundred gestures.
- **Snapshots:** 1 to 4 in the header are the first four cells of GRID. Click an empty one to store the sound and a full one to go there. The slider under them morphs by hand from one to the next.
- **GRID** has all sixteen. Shift-click overwrites, Alt-click clears. MIDI notes can recall cells too (NOTES FROM).
- **CAPTURE** freezes the last 30 seconds of output. A slot that HEARS RESAMPLE plays it, it is saved with the project, and the GRID page exports it as WAV.

### XMOD: modulation between plugins

![The XMOD page](docs/media/xmod.png)

All Zerosize plugins that run on the computer see each other, in any host. The **XMOD** page has a grid of them: pick a cell, then + ROUTE, to let something in one move something in another. The project keeps the routes, and Ctrl or Cmd with Z on this page takes back the last change of a route.

| | |
| --- | --- |
| Others can use | the four AGITATE and PEAK, the macros before and after SMOOTH, DELAY and LOOP, what is heard in the input (AMP, FLUX, F0, CONF, BRIGHT), velocity, pressure and slide, and as audio the output and each slot |
| Others can move | the pad axes, knobs, MIX and SPREAD of each slot (all cursors together), MIX, GAIN, FEEDBACK, GRID's times, every knob of the macros, AGITATE and PEAK, and as audio the main input and the sidechain |
| Not shared | choices and switches (engine, route, latency), because they have nothing in between; the host's AUTO lanes, connections and formulas, because what they move is shared itself; stored cells and the capture |

A plugin that is moved by another waits for it. It reports the wait as latency, which the host makes up for. While others move its controls, no slot gets louder than +18 dB, whatever they do. Without a route the latency and every sample of the sound stay as they are.

### Expressions

`= f0 + spread(i) * 0.12 * m1`

| | |
| --- | --- |
| Modulators | `m1`..`m4`, `ag1`..`ag4`, `pk1`..`pk4`, `a1`..`a64` (the host's AUTO lanes) |
| What is heard | `amp`, `flux`, `f0`, `conf`, `bright` |
| The played note | `vel`, `press`, `slide`, `trk` |
| Cursors | `i` runs from 0 to 1 over them, `n` is their number |
| Functions | `min`, `max`, `clamp(x, lo, hi)`, `sin`, `abs`, `spread(i)`, `quant(x, steps)`, `slew(x, up_ms, down_ms)`, `sah(x, trigger)` |

A source can only be driven by those before it: the input and MIDI, then the macros, AGITATE and PEAK.

## Building

You need a current Rust toolchain. XMOD needs libclang to build: `libclang-dev` on Linux, LLVM on Windows. On Linux you also need the other packages listed in [ci.yml](.github/workflows/ci.yml).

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
| `src/xmod` | What other plugins can hear and move, on the XMOD SDK of [zerosize-audio/mod](https://github.com/zerosize-audio/mod). `ports.rs` has one line for each port and `ids.txt` their ids, which projects store and which therefore never change |
| `src/ui` | The editor, on [zerosize-ui](https://github.com/zerosize-audio/ui) |

Everything the audio thread needs is allocated before processing starts. The latency depends on the regime chosen in SETUP and on what XMOD has to wait for, never on the engines, so changing an engine doesn't make the host re-align its tracks.

## Where it differs from the design document

- It uses [nice-plug](https://crates.io/crates/nice-plug), the maintained successor of nih-plug, because the current zerosize-ui is built for it.
- A path has one spectral stage. In the 2048-sample regime the first slot of a path that wants it gets it, and later ones use their direct form. The feedback loop and the B side of CROSS never do.
- CHISEL's Slope and Flip apply to the linear-phase form only.
- After a crossfade the outgoing voice stops when the fade ends. It does not ring on to -96 dB.
- The capture leaves through a file dialog. The editor's windowing layer cannot start a drag to the host.
- A cell recalled by a MIDI note reaches the host's parameters only while the editor is open. The sound changes either way.
- The Audio Unit has not been run yet. CI builds it and runs Apple's validation.

## License

MIT or Apache-2.0, at your option.
