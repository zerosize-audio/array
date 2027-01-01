# Sound demos

`cargo run --release --example demos -- target/demos` renders these as WAV files. Add a part of a name to render only the demos that match, such as `-- target/demos 13-`. The phrases and the patches are code: [sources.rs](../examples/demos/sources.rs) and [patches.rs](../examples/demos/patches.rs).

Demos 01 to 06 use the factory presets. For 08 to 27 the patch is written next to the WAV, as an `.array.json` file that **LOAD FILE** in the list of presets opens. All but the tour play two bars dry first, and dry and wet are made equally loud unless a peak would clip.

| | Patch | What you hear |
| --- | --- | --- |
| 01 | GLASS SWARM | an arpeggio through tuned strings; the macro bends them away from their harmonics |
| 02 | TAPE CHOIR | chords from eight tape heads, each with a filter and a drift of its own |
| 03 | CANON GRAINS | an arpeggio answered by grain heads that follow the macro one after another |
| 04 | COMB VOWELS | a voice through three formants and short tuned strings |
| 05 | RED SPIRAL | drums in a feedback loop of grains, tape and a wavefolder that each hit opens |
| 06 | CARVED AIR | chords and drums through six bands that come and go, beside the partials of a vocoder |
| 07 | GRID tour | one loop through six scenes of GRID, morphing from each to the next |
| 08 | PIANO HALO | strings that nobody plays, ringing along with a piano |
| 09 | DRUM HARP | drums strike strings that are tuned by MIDI notes (Array MIDI, or a host that sends notes to effects) |
| 10 | ROBOT CHOIR | a voice opens the partials of a chord |
| 11 | DRUM GATE | the drums on the sidechain open the bands of a pad |
| 12 | VOICE TO GUITAR | the partials of a voice turn into those of the guitar on the sidechain, as the macro turns |
| 13 | FROZEN BELLS | grain heads catch a moment of a bell and hold it, each for its own while |
| 14 | SHIMMER | a feedback loop that climbs an octave each time round, behind a piano |
| 15 | TAPE STOP | a finger on the tape at the end of every other bar |
| 16 | DUB STABS | echoes that feed on themselves, through a filter opened by the macro |
| 17 | FLUTE ORBIT | a flute, its fifth and its lower octave wander around the listener |
| 18 | FOLD BASS | each note of a bass opens the wavefolder, and the macro drives it harder |
| 19 | BAND FAN | sixteen narrow bands spread out of one place and close again |
| 20 | INSIDE OUT | the spectrum of a voice, turned upside down step by step |
| 21 | BROKEN DRUMS | drums cut into pieces that land in other places |
| 22 | BACKWARDS | the strokes of a guitar swell backwards beside it |
| 23 | METAL BARS | sticks on stiff strings, tuned to no piano |
| 24 | LOW SHADOW | low strings follow the pitch of a flute, one and two octaves below |
| 25 | WIND HARP | wind through strings, with four chords in GRID and slow morphs between them |
| 26 | SIXTEEN HEADS | sixteen heads on one tape, drawn together until they are one, and let go |
| 27 | TWO STREAMS | drums and bass in one slot, the pad from the sidechain in another, stepping back when the drums are loud |
