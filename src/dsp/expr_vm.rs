//! Expressions typed into a value field: `= f0 + spread(i) * 0.12 * m1`.
//!
//! The editor compiles text to a [`Program`], a small `Copy` value. The audio thread only ever
//! runs programs: a fixed-size stack machine that works on all sixteen lanes at once and cannot
//! fail, allocate or loop.

use std::fmt;

use super::cursor::{MAX_CURSORS, SUB_BLOCK, SimdLanes};

pub const MAX_OPS: usize = 32;
const MAX_CONSTS: usize = 14;
const MAX_STACK: usize = 12;
/// `slew` and `sah` per program.
pub const MAX_REGISTERS: usize = 2;
/// How deeply parentheses, calls and signs may nest: bounds the parser's recursion.
const MAX_DEPTH: usize = 24;

/// Host automation lanes an expression can read.
pub const AUTOS: usize = 64;

/// A value an expression reads, as an index into [`Vars`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Var(u8);

const FEATURES: [&str; 8] = [
    "amp", "flux", "f0", "conf", "bright", "vel", "press", "slide",
];
const VARS: usize = FEATURES.len() + 3 * 4 + AUTOS;

impl Var {
    pub const AMP: Self = Self(0);
    pub const FLUX: Self = Self(1);
    pub const F0: Self = Self(2);
    pub const CONF: Self = Self(3);
    pub const BRIGHT: Self = Self(4);
    pub const VEL: Self = Self(5);
    pub const PRESS: Self = Self(6);
    pub const SLIDE: Self = Self(7);

    #[must_use]
    pub const fn control(i: usize) -> Self {
        Self(8 + i as u8)
    }
    #[must_use]
    pub const fn agitate(i: usize) -> Self {
        Self(12 + i as u8)
    }
    #[must_use]
    pub const fn peak(i: usize) -> Self {
        Self(16 + i as u8)
    }
    #[must_use]
    pub const fn auto(i: usize) -> Self {
        Self(20 + i as u8)
    }

    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// The place in the order of evaluation: 0 for everything that is known before the first
    /// modulator runs, then CONTROL 1 to 4, AGITATE 1 to 4 and PEAK 1 to 4.
    #[must_use]
    pub const fn rank(self) -> u8 {
        match self.0 {
            8..=19 => self.0 - 7,
            _ => 0,
        }
    }

    fn named(name: &str) -> Option<Self> {
        if let Some(i) = FEATURES.iter().position(|f| *f == name) {
            return Some(Self(i as u8));
        }
        let digits = name.find(|c: char| c.is_ascii_digit())?;
        let (family, number) = name.split_at(digits);
        // A leading zero would give one variable two names.
        let n: usize = number.parse().ok().filter(|_| !number.starts_with('0'))?;
        match family {
            "m" if n <= 4 => Some(Self::control(n - 1)),
            "ag" if n <= 4 => Some(Self::agitate(n - 1)),
            "pk" if n <= 4 => Some(Self::peak(n - 1)),
            "a" if n <= AUTOS => Some(Self::auto(n - 1)),
            _ => None,
        }
    }
}

/// The current value of every variable on every lane.
#[derive(Clone, Copy, Debug)]
pub struct Vars([SimdLanes; VARS]);

impl Default for Vars {
    fn default() -> Self {
        Self([SimdLanes::ZERO; VARS])
    }
}

impl Vars {
    #[inline]
    pub fn get(&self, v: Var) -> &SimdLanes {
        &self.0[v.index()]
    }

    #[inline]
    pub fn set(&mut self, v: Var, lanes: SimdLanes) {
        self.0[v.index()] = lanes;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Op {
    #[default]
    Nop,
    Const(u8),
    Load(Var),
    /// The cursor's place among all of them, from 0 (the first) to 1 (the last).
    Lane,
    /// The number of cursors.
    Count,
    /// The detected pitch on the destination's own axis.
    Track,
    Add,
    Sub,
    Mul,
    Div,
    Neg,
    Min,
    Max,
    Clamp,
    Sin,
    Abs,
    Quant,
    Spread,
    Slew(u8),
    Sah(u8),
}

/// A compiled expression.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Program {
    ops: [Op; MAX_OPS],
    consts: [f32; MAX_CONSTS],
    len: u8,
    rank: u8,
}

const _: () = assert!(size_of::<Program>() < 256);

/// The memory of a program's `slew` and `sah` calls, for up to 32 lanes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Memory {
    value: [[SimdLanes; 2]; MAX_REGISTERS],
    gate: [[SimdLanes; 2]; MAX_REGISTERS],
    primed: [[bool; 2]; MAX_REGISTERS],
}

/// What a program knows about where its result goes.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// 0 for lanes 0 to 15, 1 for lanes 16 to 31 (TAPE only).
    pub bank: usize,
    pub count: usize,
    pub track: f32,
    pub sample_rate: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// Byte offset into the source.
    pub at: usize,
    pub kind: ErrorKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Empty,
    UnknownName(String),
    /// What the parser was looking for.
    Expected(&'static str),
    WrongArguments {
        name: &'static str,
        takes: usize,
    },
    BadNumber,
    TooLong,
    TooManyRegisters,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ErrorKind::Empty => write!(f, "nothing to compute"),
            ErrorKind::UnknownName(n) => write!(f, "unknown name '{n}'"),
            ErrorKind::Expected(what) => write!(f, "expected {what} at {}", self.at + 1),
            ErrorKind::WrongArguments { name, takes: 1 } => write!(f, "{name} takes 1 value"),
            ErrorKind::WrongArguments { name, takes } => write!(f, "{name} takes {takes} values"),
            ErrorKind::BadNumber => write!(f, "not a number at {}", self.at + 1),
            ErrorKind::TooLong => write!(f, "too long"),
            ErrorKind::TooManyRegisters => {
                write!(f, "at most {MAX_REGISTERS} of slew and sah")
            }
        }
    }
}

impl std::error::Error for ParseError {}

const FUNCTIONS: [(&str, usize, Op); 10] = [
    ("min", 2, Op::Min),
    ("max", 2, Op::Max),
    ("clamp", 3, Op::Clamp),
    ("sin", 1, Op::Sin),
    ("abs", 1, Op::Abs),
    ("quant", 2, Op::Quant),
    ("spread", 1, Op::Spread),
    ("slew", 3, Op::Slew(0)),
    ("sah", 2, Op::Sah(0)),
    ("neg", 1, Op::Neg),
];

struct Parser<'a> {
    text: &'a str,
    at: usize,
    depth: usize,
    stack: usize,
    registers: u8,
    consts: usize,
    out: Program,
}

type Parsed = Result<(), ParseError>;

impl Parser<'_> {
    fn error<T>(&self, kind: ErrorKind) -> Result<T, ParseError> {
        Err(ParseError { at: self.at, kind })
    }

    /// The next character that is not a space, not consumed.
    fn peek(&mut self) -> Option<char> {
        let rest = &self.text[self.at..];
        self.at += rest.len() - rest.trim_start().len();
        self.text[self.at..].chars().next()
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        if found {
            self.at += c.len_utf8();
        }
        found
    }

    /// Consume while `keep` holds.
    fn take(&mut self, keep: impl Fn(char) -> bool) -> &str {
        let rest = &self.text[self.at..];
        let len = rest.find(|c| !keep(c)).unwrap_or(rest.len());
        self.at += len;
        &rest[..len]
    }

    /// Append `op`, which takes `pops` values off the stack and leaves one.
    fn emit(&mut self, op: Op, pops: usize) -> Parsed {
        let len = usize::from(self.out.len);
        self.stack = self.stack - pops + 1;
        if len == MAX_OPS || self.stack > MAX_STACK {
            return self.error(ErrorKind::TooLong);
        }
        self.out.ops[len] = op;
        self.out.len += 1;
        Ok(())
    }

    fn nested(&mut self, inner: impl FnOnce(&mut Self) -> Parsed) -> Parsed {
        if self.depth == MAX_DEPTH {
            return self.error(ErrorKind::TooLong);
        }
        self.depth += 1;
        inner(self)?;
        self.depth -= 1;
        Ok(())
    }

    fn sum(&mut self) -> Parsed {
        self.product()?;
        loop {
            let op = match self.peek() {
                Some('+') => Op::Add,
                Some('-') => Op::Sub,
                _ => return Ok(()),
            };
            self.at += 1;
            self.product()?;
            self.emit(op, 2)?;
        }
    }

    fn product(&mut self) -> Parsed {
        self.signed()?;
        loop {
            let op = match self.peek() {
                Some('*') => Op::Mul,
                Some('/') => Op::Div,
                _ => return Ok(()),
            };
            self.at += 1;
            self.signed()?;
            self.emit(op, 2)?;
        }
    }

    fn signed(&mut self) -> Parsed {
        if self.eat('-') {
            self.nested(Self::signed)?;
            self.emit(Op::Neg, 1)
        } else {
            self.value()
        }
    }

    fn value(&mut self) -> Parsed {
        match self.peek() {
            Some('(') => {
                self.at += 1;
                self.nested(Self::sum)?;
                self.close()
            }
            Some(c) if c.is_ascii_digit() || c == '.' => self.number(),
            Some(c) if c.is_ascii_alphabetic() => self.name(),
            _ => self.error(ErrorKind::Expected("a value")),
        }
    }

    fn close(&mut self) -> Parsed {
        if self.eat(')') {
            Ok(())
        } else {
            self.error(ErrorKind::Expected("')'"))
        }
    }

    fn number(&mut self) -> Parsed {
        let start = self.at;
        let parsed = self.take(|c| c.is_ascii_digit() || c == '.').parse::<f32>();
        let Some(v) = parsed.ok().filter(|v| v.is_finite()) else {
            self.at = start;
            return self.error(ErrorKind::BadNumber);
        };
        if self.consts == MAX_CONSTS {
            return self.error(ErrorKind::TooLong);
        }
        self.out.consts[self.consts] = v;
        self.consts += 1;
        self.emit(Op::Const(self.consts as u8 - 1), 0)
    }

    fn name(&mut self) -> Parsed {
        let start = self.at;
        let name = self
            .take(|c| c.is_ascii_alphanumeric() || c == '_')
            .to_ascii_lowercase();
        if let Some((name, takes, op)) = FUNCTIONS.into_iter().find(|f| f.0 == name) {
            return self.call(name, takes, op);
        }
        match name.as_str() {
            "i" => self.emit(Op::Lane, 0),
            "n" => self.emit(Op::Count, 0),
            "trk" => self.emit(Op::Track, 0),
            _ => {
                let Some(var) = Var::named(&name) else {
                    self.at = start;
                    return self.error(ErrorKind::UnknownName(name));
                };
                self.out.rank = self.out.rank.max(var.rank());
                self.emit(Op::Load(var), 0)
            }
        }
    }

    fn call(&mut self, name: &'static str, takes: usize, op: Op) -> Parsed {
        if !self.eat('(') {
            return self.error(ErrorKind::Expected("'('"));
        }
        let mut given = 0;
        if self.peek() != Some(')') {
            loop {
                self.nested(Self::sum)?;
                given += 1;
                if !self.eat(',') {
                    break;
                }
            }
        }
        self.close()?;
        if given != takes {
            return self.error(ErrorKind::WrongArguments { name, takes });
        }
        let op = match op {
            Op::Slew(_) | Op::Sah(_) => {
                let r = self.registers;
                if usize::from(r) == MAX_REGISTERS {
                    return self.error(ErrorKind::TooManyRegisters);
                }
                self.registers += 1;
                if matches!(op, Op::Slew(_)) {
                    Op::Slew(r)
                } else {
                    Op::Sah(r)
                }
            }
            op => op,
        };
        self.emit(op, takes)
    }
}

impl Program {
    /// Compile `text`, with or without its leading `=`.
    ///
    /// # Errors
    /// If the text is not an expression, or needs more than a program can hold.
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let mut p = Parser {
            text,
            at: 0,
            depth: 0,
            stack: 0,
            registers: 0,
            consts: 0,
            out: Self {
                ops: [Op::Nop; MAX_OPS],
                consts: [0.0; MAX_CONSTS],
                len: 0,
                rank: 0,
            },
        };
        p.eat('=');
        if p.peek().is_none() {
            return p.error(ErrorKind::Empty);
        }
        p.sum()?;
        if p.peek().is_some() {
            return p.error(ErrorKind::Expected("an operator"));
        }
        Ok(p.out)
    }

    /// The last modulator it reads, in the order of evaluation ([`Var::rank`]).
    #[must_use]
    pub fn rank(&self) -> u8 {
        self.rank
    }

    /// The value on sixteen lanes. Always finite.
    pub fn run(&self, vars: &Vars, memory: &mut Memory, place: &Place) -> SimdLanes {
        let mut stack = [SimdLanes::ZERO; MAX_STACK];
        // Points one above the top value.
        let mut top = 0;
        for op in &self.ops[..usize::from(self.len)] {
            let pops = match op {
                Op::Nop => continue,
                Op::Const(_) | Op::Load(_) | Op::Lane | Op::Count | Op::Track => 0,
                Op::Neg | Op::Sin | Op::Abs | Op::Spread => 1,
                Op::Add
                | Op::Sub
                | Op::Mul
                | Op::Div
                | Op::Min
                | Op::Max
                | Op::Quant
                | Op::Sah(_) => 2,
                Op::Clamp | Op::Slew(_) => 3,
            };
            top -= pops;
            let args = [
                stack[top],
                stack[(top + 1).min(MAX_STACK - 1)],
                stack[(top + 2).min(MAX_STACK - 1)],
            ];
            stack[top] = self.apply(*op, &args, vars, memory, place);
            top += 1;
        }
        let mut out = stack[0];
        for v in &mut out.0 {
            *v = if v.is_finite() { *v } else { 0.0 };
        }
        out
    }

    #[inline]
    fn apply(
        &self,
        op: Op,
        [a, b, c]: &[SimdLanes; 3],
        vars: &Vars,
        memory: &mut Memory,
        place: &Place,
    ) -> SimdLanes {
        let each = |f: &dyn Fn(usize) -> f32| SimdLanes::from_fn(f);
        match op {
            Op::Nop => *a,
            Op::Const(k) => SimdLanes::splat(self.consts[usize::from(k)]),
            Op::Load(v) => *vars.get(v),
            Op::Lane => {
                let last = place.count.saturating_sub(1).max(1) as f32;
                each(&|i| (place.bank * MAX_CURSORS + i) as f32 / last)
            }
            Op::Count => SimdLanes::splat(place.count as f32),
            Op::Track => SimdLanes::splat(place.track),
            Op::Add => each(&|i| a[i] + b[i]),
            Op::Sub => each(&|i| a[i] - b[i]),
            Op::Mul => each(&|i| a[i] * b[i]),
            Op::Div => each(&|i| if b[i].abs() < 1e-9 { 0.0 } else { a[i] / b[i] }),
            Op::Neg => each(&|i| -a[i]),
            Op::Min => each(&|i| a[i].min(b[i])),
            Op::Max => each(&|i| a[i].max(b[i])),
            // `f32::clamp` panics on swapped bounds.
            Op::Clamp => each(&|i| a[i].max(b[i]).min(c[i])),
            Op::Sin => each(&|i| a[i].sin()),
            Op::Abs => each(&|i| a[i].abs()),
            Op::Quant => each(&|i| {
                let steps = b[i].abs();
                if steps < 1e-6 {
                    a[i]
                } else {
                    (a[i] * steps).round() / steps
                }
            }),
            Op::Spread => {
                // One cursor alone sits in the middle.
                let alone = place.count < 2;
                each(&|i| if alone { 0.0 } else { 2.0 * a[i] - 1.0 })
            }
            Op::Slew(r) => {
                let r = usize::from(r);
                let state = &mut memory.value[r][place.bank];
                if !std::mem::replace(&mut memory.primed[r][place.bank], true) {
                    *state = finite(a);
                }
                let tick = 1000.0 * SUB_BLOCK as f32 / place.sample_rate;
                for i in 0..MAX_CURSORS {
                    let ms = if a[i] > state[i] { b[i] } else { c[i] };
                    let share = 1.0 - (-tick / ms.max(1e-3)).exp();
                    let next = state[i] + (a[i] - state[i]) * share;
                    if next.is_finite() {
                        state[i] = next;
                    }
                }
                *state
            }
            Op::Sah(r) => {
                let r = usize::from(r);
                let (state, gate) = (
                    &mut memory.value[r][place.bank],
                    &mut memory.gate[r][place.bank],
                );
                if !std::mem::replace(&mut memory.primed[r][place.bank], true) {
                    *state = finite(a);
                }
                for i in 0..MAX_CURSORS {
                    if b[i] > 0.5 && gate[i] <= 0.5 && a[i].is_finite() {
                        state[i] = a[i];
                    }
                    gate[i] = b[i];
                }
                *state
            }
        }
    }
}

fn finite(v: &SimdLanes) -> SimdLanes {
    SimdLanes::from_fn(|i| if v[i].is_finite() { v[i] } else { 0.0 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::cursor::Rng;

    const PLACE: Place = Place {
        bank: 0,
        count: 5,
        track: 0.7,
        sample_rate: 48_000.0,
    };

    fn vars() -> Vars {
        let mut v = Vars::default();
        v.set(Var::BRIGHT, SimdLanes::splat(0.5));
        v.set(Var::F0, SimdLanes::splat(0.4));
        v.set(Var::control(0), SimdLanes::splat(1.0));
        v.set(Var::agitate(0), SimdLanes::from_fn(|i| i as f32 * 0.1));
        v.set(Var::auto(63), SimdLanes::splat(0.25));
        v
    }

    fn eval(text: &str) -> SimdLanes {
        let p = Program::parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        p.run(&vars(), &mut Memory::default(), &PLACE)
    }

    #[track_caller]
    fn is(text: &str, lane: usize, want: f32) {
        let got = eval(text)[lane];
        assert!((got - want).abs() < 1e-5, "{text} on lane {lane}: {got}");
    }

    #[test]
    fn arithmetic_and_precedence() {
        is("= 1 + 2 * 3 - 4 / 2", 0, 5.0);
        is("(1 + 2) * -3", 0, -9.0);
        is("--2", 0, 2.0);
        is("8 / 2 / 2 - 1 - 1", 0, 0.0);
        is("1 / 0", 0, 0.0);
        is("clamp(5, 0, 1) + min(1, 2) + max(1, 2) + abs(-3)", 0, 7.0);
        is("quant(0.26, 4)", 0, 0.25);
    }

    #[test]
    fn the_examples_of_the_manual_work() {
        is("= 0.2 + bright * 0.6", 3, 0.5);
        is("= f0 + spread(i) * 0.12 * m1", 0, 0.28);
        is("= f0 + spread(i) * 0.12 * m1", 2, 0.4);
        is("= f0 + spread(i) * 0.12 * m1", 4, 0.52);
        is("= slew(amp, 10, 200) * ag1", 0, 0.0);
        is("A64 + trk + i / n", 1, 0.25 + 0.7 + 0.05);
        is("i", 4, 1.0);
    }

    #[test]
    fn slew_takes_its_times_and_sah_holds() {
        let p = Program::parse("slew(amp, 10, 200)").expect("valid");
        let (mut v, mut m) = (vars(), Memory::default());
        p.run(&v, &mut m, &PLACE);
        v.set(Var::AMP, SimdLanes::splat(1.0));
        // 10 ms are 15 ticks at 48 kHz: one time constant.
        let up = (0..15).fold(0.0, |_, _| p.run(&v, &mut m, &PLACE)[7]);
        assert!((up - 0.632).abs() < 0.01, "{up}");

        let p = Program::parse("sah(ag1, amp)").expect("valid");
        let mut m = Memory::default();
        v.set(Var::AMP, SimdLanes::ZERO);
        p.run(&v, &mut m, &PLACE);
        v.set(Var::agitate(0), SimdLanes::splat(0.9));
        assert!((p.run(&v, &mut m, &PLACE)[3] - 0.3).abs() < 1e-6);
        v.set(Var::AMP, SimdLanes::splat(1.0));
        assert!((p.run(&v, &mut m, &PLACE)[3] - 0.9).abs() < 1e-6);
    }

    #[test]
    fn mistakes_are_explained() {
        let says = |t: &str| Program::parse(t).expect_err(t).to_string();
        assert_eq!(says("="), "nothing to compute");
        assert_eq!(says("= foo + 1"), "unknown name 'foo'");
        assert_eq!(says("m5"), "unknown name 'm5'");
        assert_eq!(says("m0"), "unknown name 'm0'");
        assert_eq!(says("a65"), "unknown name 'a65'");
        assert_eq!(says("min(1)"), "min takes 2 values");
        assert_eq!(says("sin()"), "sin takes 1 value");
        assert_eq!(says("(1 + 2"), "expected ')' at 7");
        assert_eq!(says("1 +"), "expected a value at 4");
        assert_eq!(says("1 2"), "expected an operator at 3");
        assert_eq!(says("1.2.3"), "not a number at 1");
        assert_eq!(
            says("sah(1,1)+sah(1,1)+sah(1,1)"),
            "at most 2 of slew and sah"
        );
    }

    #[test]
    fn rank_is_the_last_modulator_read() {
        let rank = |t| Program::parse(t).expect("valid").rank();
        assert_eq!(rank("amp + a3"), 0);
        assert_eq!(rank("m2 * ag3"), Var::agitate(2).rank());
        assert!(Var::control(3).rank() < Var::agitate(0).rank());
        assert!(Var::agitate(3).rank() < Var::peak(0).rank());
    }

    #[test]
    fn no_input_breaks_the_parser_or_the_machine() {
        const PIECES: [&str; 36] = [
            "(",
            ")",
            "(",
            ")",
            ",",
            "+",
            "-",
            "*",
            "/",
            "=",
            " ",
            ".",
            "0",
            "1e9",
            "9999999999",
            "0.5",
            "i",
            "n",
            "f0",
            "ag1",
            "m4",
            "pk2",
            "a64",
            "trk",
            "slew(",
            "sah(",
            "sin(",
            "clamp(",
            "quant(",
            "spread(",
            "min(",
            "\u{e9}",
            "\u{1f600}",
            "\t",
            "_",
            "nan",
        ];
        let mut rng = Rng::new(77);
        let v = vars();
        let mut valid = 0;
        for round in 0..200_000 {
            let text: String = if round % 4 == 0 {
                (0..rng.next_u32() % 40)
                    .filter_map(|_| char::from_u32(rng.next_u32() % 0x250))
                    .collect()
            } else {
                (0..rng.next_u32() % 24)
                    .map(|_| PIECES[rng.next_u32() as usize % PIECES.len()])
                    .collect()
            };
            if let Ok(p) = Program::parse(&text) {
                valid += 1;
                let mut m = Memory::default();
                for _ in 0..3 {
                    let out = p.run(&v, &mut m, &PLACE);
                    assert!(out.0.iter().all(|x| x.is_finite()), "{text}");
                }
            }
        }
        assert!(valid > 1000, "the generator found {valid} valid programs");
        for deep in ["(", "-", "sin(", "min(1,"] {
            assert!(Program::parse(&deep.repeat(100_000)).is_err());
        }
        let long = vec!["1"; 40].join("+");
        assert_eq!(Program::parse(&long).unwrap_err().kind, ErrorKind::TooLong);
    }
}
