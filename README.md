# Array

[![CI](https://github.com/zerosize-audio/array/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/zerosize-audio/array/actions/workflows/ci.yml)

![The editor](docs/media/sound.png)

Array is an audio effect that puts up to 16 cursors on a pad and gives each one its own voice: a string, a filter band, a tape head, a grain, a partial or a point in a room. Three slots run one engine each. Two delay-aligned paths, a modulation graph with a separate value for every cursor, and a 4x4 grid of scenes to move between hold them together.

It is a CLAP and VST3 plugin for macOS, Windows and Linux, and an Audio Unit on macOS.

**It is young.** This is version 0.1.5. Expect rough edges, and please [report](https://github.com/zerosize-audio/array/issues) what you find.

**[User guide](https://zerosize-audio.github.io/array/)** · [Engines](#engines) · [Install](#install) · [Using it](#using-it) · [XMOD](#xmod-modulation-between-plugins) · [Expressions](#expressions) · [Sound demos](#sound-demos) · [Building](#building) · [Contributing](#contributing) · [License](#license-and-credits)

## Engines

| Engine | A cursor is | X, Y, Z |
| --- | --- | --- |
| CHISEL | a filter band, minimum-phase or linear-phase | pitch, width, gain |
| RESON | a tuned waveguide that can ring for ever | pitch, decay, gain |
| LORIS | a partial of a vocoder, or a share of up to 128 partials that rebuild the input | pitch, noise, gain |
| GRAIN | one of 8 grain heads | delay, shift, gain |
| TAPE | one of 32 playback heads on a varispeed tape | delay, cutoff, gain |
| SPACE/FOLD | a moving source in a room, through a wavefolder | distance, azimuth, drive |

Array comes with 100 presets in ten banks, and seven more to start from: [docs/presets.md](docs/presets.md) lists them. [docs/demos.md](docs/demos.md) has 27 short examples of what the engines do, alone and together.

## Install

The easy way is [Zerosize Audio Manager](https://github.com/zerosize-audio/manager#install), a free app for macOS, Windows and Linux: find Array in its list and press **INSTALL**. It puts the plugins where your DAW looks for them, clears the macOS download flag and offers each update.

To install by hand, download the file for your system from the [latest release](https://github.com/zerosize-audio/array/releases/latest), or [build the plugins](#building) yourself.

| System | File | Put the plugins in |
| --- | --- | --- |
| macOS 11 or newer, Apple silicon or Intel | `Array-…-macOS.zip` | `CLAP`, `VST3` and `Components` (Audio Unit) in `~/Library/Audio/Plug-Ins` |
| Windows 10 or newer, 64-bit | `Array-…-Windows.zip` | `C:\Program Files\Common Files\CLAP` and `C:\Program Files\Common Files\VST3` |
| Linux, x86-64, glibc 2.35 or newer | `Array-…-Linux.zip` | `~/.clap` and `~/.vst3` |

You need only the format your DAW uses. The macOS build isn't notarized. If your DAW refuses to load it, clear the download flag of that format:

```sh
xattr -dr com.apple.quarantine ~/Library/Audio/Plug-Ins/CLAP/Array.clap
xattr -dr com.apple.quarantine ~/Library/Audio/Plug-Ins/VST3/Array.vst3
xattr -dr com.apple.quarantine ~/Library/Audio/Plug-Ins/Components/Array.component
```

Your DAW will list two plugins. **Array** is an audio effect with a sidechain. **Array MIDI** is the same effect for hosts that only send notes to plugins that ask for them.

## Using it

Everything that makes the sound is on one page, **SOUND**, in the order of the sound: the path through the three slots at the top, the slot you clicked with its plane of cursors and its controls, and along the bottom everything that can move a control. The line above the tabs says what the thing under the pointer does.

The [user guide](https://zerosize-audio.github.io/array/) explains every engine and control, with drawings you can play with. The **?** in the header opens it at the part about what you see. It is `docs/index.html`, and a test keeps its tables in step with the code.

- **Presets:** click the name in the header for the list, a bank first and then a preset. The arrows beside the name step through all of them. MACRO 1 has a job in each, and the line above the tabs says which when you point at the name. SAVE FILE and LOAD FILE at the end of the list keep a sound outside the project.
- **Path:** click a slot to work on it, and its lamp to switch it off. ROUTE rewires the three.
- **Plane:** click adds a cursor and double-click removes it. Drag moves the selection, and dragging over empty space selects. The name on the upright axis chooses which of two values runs up. The other is the halo, and turns with the wheel. Shift is fine, Alt keeps to one axis, and Ctrl or Cmd pulls the cursors after the pointer on a rubber band. ARRANGE places them all at once: evenly, on the harmonics, or on a chord.
- **Cursors:** the three sliders under the plane belong to the selected cursor. With several, or none, they move them together and keep their distances. In GRAIN and LORIS, FREEZE or a right-click holds what a cursor plays.
- **Modulation:** drag the ring of a source onto a control or a cursor, or click the ring and then the control. With Ctrl or Cmd held it starts at 0 %. The list under the controls has everything that moves the one you last touched, with its depth. ADD SOURCE there has all the sources, a formula, and a lane for the host to automate. The blue band on a slider is how far its sources reach, and the dots are where the cursors are now. Pointing at a source frames what it moves. A click on its curve opens its settings on **MODULATION**.
- **Typed values:** double-click a slider. `440 Hz` or `-6 dB` sets a value, and `=` starts a formula. Alt-click goes back to the default.
- **RANDOM** moves everything in the slot that isn't locked, as far as the slider beside it says. Right-click a control to lock it. R over a control changes that one alone.
- **UNDO** and REDO (Ctrl or Cmd with Z, and with Shift) go back through a hundred gestures.
- **Snapshots:** 1 to 4 in the header are the first four cells of GRID. Click an empty one to store the sound and a full one to go there. Once two are full, a slider under them morphs by hand from one to the next.
- **GRID** has all sixteen. Shift-click overwrites, Alt-click clears. MIDI notes can recall cells too (NOTES FROM).
- **CAPTURE** on GRID holds the last 30 seconds of output, and FREEZE keeps them. A slot that HEARS RESAMPLE plays it, it is saved with the project, and EXPORT WAV makes a file of it.
- **SETUP** has the latency, the size of the window, and the colours: the editor is dark, or [LIGHT](docs/media/light.png) if you choose so for the project. The space station behind the pages is a switch there.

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

## Sound demos

The demos are made by the plugin itself, from phrases that are made in code too, so there is no audio in this repository. This renders all 27 as WAV files:

```sh
cargo run --release --example demos -- target/demos
```

Each one plays two bars dry and then all of it through the plugin. Next to demos 08 to 27 you also get the patch, as an `.array.json` file that **LOAD FILE** in the list of presets opens. [docs/demos.md](docs/demos.md) says what to listen for.

## Building

You need [Rust](https://rustup.rs) 1.97 or newer, and libclang for XMOD.

- **Linux:** `sudo apt install libclang-dev libgl-dev libx11-xcb-dev libxcb1-dev libxcb-dri2-0-dev libxcb-icccm4-dev libxcb-shape0-dev libxcb-xfixes0-dev libxcursor-dev libxkbcommon-x11-dev libwayland-dev` (Debian and Ubuntu)
- **Windows:** [LLVM](https://releases.llvm.org) and the Visual Studio build tools
- **macOS:** the Xcode command line tools

```sh
git clone https://github.com/zerosize-audio/array.git
cd array
cargo xtask bundle array --release              # for this computer
cargo xtask bundle-universal array --release    # for both kinds of Mac
```

The plugins land in `target/bundled`.

You can try most of it without a DAW:

```sh
cargo run --example snapshot -- target/snapshots 2    # every page as a PNG, without a window
cargo run --example window                            # the real editor in a small CLAP host (Linux, X11)
```

## How it is put together

| | |
| --- | --- |
| `src/dsp` | The processor. It knows nothing of hosts or windows. `engines` has the six engines, `topology` the routes, `mod_dag` the modulators, `expr_vm` the expressions. `cargo run --release --example cost` measures what it costs, and whether a change to it can be heard |
| `src/params.rs` | The host's parameters: a fixed tree of 128 |
| `src/state.rs` | What a project and a preset file hold |
| `src/presets` | The presets, a file for each bank. `cargo run --release --example levels` measures them and finds their gains |
| `src/shared.rs` | The exchange between editor and audio thread: triple buffers and atomics, no locks on the audio side |
| `src/xmod` | What other plugins can hear and move, on the XMOD SDK of [zerosize-audio/mod](https://github.com/zerosize-audio/mod). `ports.rs` has one line for each port and `ids.txt` their ids, which projects store and which therefore never change |
| `src/ui` | The editor, on [zerosize-ui](https://github.com/zerosize-audio/ui) |

Everything the audio thread needs is allocated before processing starts. The latency depends on the regime chosen in SETUP and on what XMOD has to wait for, never on the engines, so changing an engine doesn't make the host re-align its tracks.

## Where it differs from the design document

- It uses [nice-plug](https://crates.io/crates/nice-plug), the maintained successor of nih-plug, because the current zerosize-ui is built for it.
- A path has one spectral stage. In the SPECTRAL regime, which is 2048 samples late at 48 kHz and as many milliseconds at higher rates, the first slot of a path that wants it gets it, and later ones use their direct form. The feedback loop and the B side of CROSS never do.
- CHISEL's Slope and Flip apply to the linear-phase form only.
- After a crossfade the outgoing voice stops when the fade ends. It does not ring on to -96 dB.
- The capture leaves through a file dialog. The editor's windowing layer cannot start a drag to the host.
- A cell recalled by a MIDI note reaches the host's parameters only while the editor is open. The sound changes either way.
- The Audio Unit has not been run yet. CI builds it and runs Apple's validation.

## Contributing

Bug reports and pull requests are welcome. For a bug, say which system, DAW and format you use, and attach the patch if you can (**SAVE FILE** in the list of presets).

CI runs these on every push, and all have to pass:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

- **The audio thread** must not allocate, lock or wait. Debug builds, and so the tests, abort when it allocates.
- **Ids are for ever.** Projects store the ids of the host's parameters and those in `src/xmod/ids.txt`. Add new ones, but don't change or reuse any.
- **Sound changes** need a test that fails without them, as the tests next to each engine do.

## License and credits

The code is [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), whichever you prefer. Unless you say otherwise, what you contribute is under both. The libraries it uses keep their own licenses.

Array is built on [nice-plug](https://crates.io/crates/nice-plug), [egui](https://github.com/emilk/egui), [zerosize-ui](https://github.com/zerosize-audio/ui) with the Geist fonts (SIL OFL 1.1), and [XMOD](https://github.com/zerosize-audio/mod). VST is a trademark of Steinberg Media Technologies GmbH.
