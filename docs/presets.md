# Presets

Click the name in the header to open the list: banks on the left, their presets on the right. The arrows beside the name step through all of them. Point at the name to read what the preset does.

In every bank but START, MACRO 1 (M1) changes the preset the way the table says. All are set so that the limiter at the end has next to nothing to do with a signal around -19 dB RMS, and are roughly as loud as what goes in.

`cargo run --release --example demos -- target/demos presets-` renders one WAV file for each of these banks: every preset for two bars, the second with MACRO 1 going up.

## START

| | |
| --- | --- |
| INIT | One string, one tape, one room. A place to begin. |
| GLASS SWARM | Detuned strings that drift apart, in a tape's echoes. |
| TAPE CHOIR | Eight taps with filters that open with the playing. |
| CANON GRAINS | Six heads that follow MACRO 1, one after another. |
| COMB VOWELS | Combs that ring on the pitch they hear. |
| RED SPIRAL | A loop that shifts a little further each time. |
| CARVED AIR | Bands that open and close beside pure partials. |

## STRINGS

| | |
| --- | --- |
| SYMPATHY | Twelve open strings ring along with you. M1: how long. |
| TWELVE STRING | Six pairs, each a little apart. M1: further apart. |
| BOWED GLASS | High plates that take their time. M1: bends the glass. |
| TUBULAR | Long pipes struck by what you play. M1: larger pipes. |
| BUZZING BRIDGE | Bright strings against a fretboard. M1: more buzz. |
| PREPARED | Every string has something else stuck in it. M1: more of it. |
| OCTAVE TOWER | One note in seven octaves. M1: climbs a fifth. |
| SLACK STRINGS | Loud notes pull the pitch down. M1: how far. |
| MUTED MINOR | A ninth chord under the palm of the hand. M1: lifts it. |
| HOLLOW REEDS | Pipes without their even overtones. M1: opens them. |

## FILTERS

| | |
| --- | --- |
| MOUTH | Three formants. M1: closes the lips. |
| NOTCH FOREST | Twelve narrow cuts that wander. M1: wider cuts. |
| TELEPHONE | A small speaker in a small box. M1: a smaller one. |
| SLOW SWEEP | A resonant low-pass on a six second swing. M1: opens it. |
| SPECTRUM LADDER | Bands carried up the spectrum. M1: how far up. |
| HALF MIRROR | Half of each band stands on its head. M1: the rest. |
| THREE WAY DANCE | Low, middle and high take turns. M1: a wilder dance. |
| OPEN ON HIT | Each attack throws the filter open. M1: always open. |
| OTHER THROAT | Moves the formants and leaves the timing. M1: from large to small. |
| HARMONIC COMB | Bands on the overtones of what you play. M1: narrower. |

## VOICES

| | |
| --- | --- |
| SINE GHOST | What you play, in a few pure tones. M1: breath. |
| CHORD MACHINE | Sixteen tones of one chord, opened by your sound. M1: slower. |
| OCTAVE CHOIR | Voices an octave above the tones they hear. M1: two octaves. |
| BREATH ORGAN | Tuned air. M1: from air to tone. |
| LOWER PARTNER | Someone hums an octave below. M1: how loud. |
| BELL FOUNDRY | The crooked partials of a church bell. M1: a smaller bell. |
| CLARINET CLUB | Odd harmonics only, over one low note. M1: fuller tones. |
| WHISPERER | Everything said again without a voice. M1: some voice. |
| PARTIAL DRIFT | Your sound rebuilt from sixteen partials that come loose. M1: looser. |
| FIFTH SHADOW | A fifth above, late and soft. M1: turns up the light. |

## GRAINS

| | |
| --- | --- |
| CLOUD NINE | Eight heads scattered over a second. M1: further back. |
| OCTAVE HAZE | A soft octave above, over and over. M1: feeds it. |
| REVERSE HALO | The last half second, backwards. M1: longer pieces. |
| STUTTER GLASS | Tiny grains with their own buzz. M1: further apart. |
| SLOW MOTION | Every moment lasts four times as long. M1: stands still. |
| STACKED FIFTHS | Four voices, a fifth between each. M1: pulls them together. |
| SKIPPING DISC | Each attack throws the needle somewhere else. M1: further. |
| SLOW TWIN | Someone larger, an octave down, always behind. M1: closer. |
| FREEZE FRAME | M1 past the middle holds what is sounding. |
| PITCH RAIN | Drops that fall on the notes of a scale. M1: heavier rain. |

## ECHOES

| | |
| --- | --- |
| SLAP | One short echo on worn tape. M1: later. |
| PING PONG | From side to side, a little darker each time. M1: faster. |
| MIDNIGHT DUB | Dark echoes with a resonant edge. M1: opens the filter. |
| SEASICK | A motor on its last legs. M1: worse. |
| THREE HEADS | The old machine: three heads, one loop. M1: tape speed. |
| GOLDEN TAPS | Sixteen taps that never fall together. M1: crowds them. |
| CELLAR ECHO | Only the bass comes back. M1: more of the rest. |
| HALF SPEED | Fresh takes on a tape that runs too slow. M1: faster again. |
| ENSEMBLE | Six short lines that never agree. M1: agree less. |
| JET WASH | Two machines run against each other. M1: feeds the jet. |

## ROOMS

| | |
| --- | --- |
| SMALL ROOM | First reflections of a wooden room. M1: a larger one. |
| ORBIT | Goes around your head every five seconds. M1: faster steps. |
| FLY BY | Each attack passes you at speed. M1: from further away. |
| WIDE DOUBLE | The same take twice, left and right. M1: a looser double. |
| FAR FIELD | Across a valley. M1: across two. |
| ROTOR | A horn that turns in a cabinet. M1: brakes and speeds up. |
| TWO ROOMS | A dry room on the left, a wet one on the right. M1: the door. |
| TREMOLO WALK | Comes and goes as it wanders. M1: walks away. |
| BATHROOM TILE | Hard walls close by. M1: harder. |
| WEIGHTLESS | Eight copies float without a floor. M1: lets go. |

## DIRT

| | |
| --- | --- |
| WARM CREASE | A little weight and a little edge. M1: more. |
| HARD CREASE | Folds the wave many times over. M1: once more. |
| LEANING TUBE | Bends one side of the wave only. M1: leans further. |
| MIDDLE BURNS | Dirt in the middle, the rest stays clean. M1: hotter. |
| TOUCH TO TEAR | Clean when soft, torn when loud. M1: tears sooner. |
| RUSTY CHIMES | Struck metal, then sandpaper. M1: coarser. |
| LOW GROWL | An animal under the floor. M1: it wakes up. |
| LOST STATION | Radio from far away, fading in and out. M1: loses the signal. |
| OCTAVE DIRT | One octave up and one down, crushed together. M1: crushes. |
| SCORCHED TAPE | The echoes are more broken than the sound. M1: repeats. |

## LOOPS

| | |
| --- | --- |
| RISING FIFTHS | Climbs by a fifth on every round. M1: more rounds. |
| SINKING HALL | Each round is a step lower. M1: sinks faster. |
| RINGING PIPE | A comb inside a loop. M1: tunes the pipe. |
| SLOW BLOOM | Grows long after you stop. M1: grows longer. |
| WHISTLER | A narrow band that nearly takes off. M1: its pitch. |
| PALE COPY | Every repeat is made of fewer partials. M1: more breath. |
| MELTING CLOCK | Repeats lose their grip on pitch. M1: all of it. |
| STAIR OF FOURTHS | Up a fourth, down an octave, again. M1: in reverse. |
| THIN ICE | Loses its bass on every round and starts to glitter. M1: thinner. |
| LONG MEMORY | Three seconds later it all comes back. M1: sooner. |

## RHYTHM

| | |
| --- | --- |
| CHOPPER | Cuts everything into eighths at 120. M1: twice as fast. |
| FOUR TREMOLOS | Four bands, four speeds. M1: deeper. |
| RATCHET | Each attack repeats five times. M1: how loud. |
| WALKING FILTER | Another band on every beat. M1: longer strides. |
| HIT THE ECHO | Only the attacks reach the tape. M1: all of it does. |
| BREATHING PAD | Swells between the notes. M1: a longer wash. |
| COIN TOSS | Half of the attacks jump an octave. M1: louder jumps. |
| THREE AGAINST 4 | Two strings struck in three, two in four. M1: longer strings. |
| PULSE COMB | A comb that knocks sixteen times a bar. M1: tunes it up. |
| STEP SHIFTER | Changes key on every beat. M1: larger steps. |

## PLAYED

| | |
| --- | --- |
| KEY STRINGS | Notes tune the strings, the input strikes them. M1: longer. |
| PLUCK GATE | A note lets a pluck of the input through, at its pitch. M1: longer. |
| STRUCK BY SIDE | The sidechain strikes the strings of a chord. M1: brighter. |
| SPLICED TWINS | Partials between the input and the sidechain. M1: from one to the other. |
| SIDE TALKER | The sidechain opens the bands of the input. M1: ducks them. |
| MAKE WAY | Echoes step back when the sidechain plays. M1: further back. |
| HARDER IS OLDER | Velocity folds the sound, pressure opens it. M1: folds all. |
| NOTE ECHO | Every note throws the input into the tape. M1: a shorter tape. |
| SIDE CLOUD | Grains of the sidechain around the dry input. M1: higher. |
| SLIDE GUITAR | Slide bends the strings, notes tune them. M1: bends too. |
