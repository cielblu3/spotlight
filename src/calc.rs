//! Inline calculator and unit converter. Pure functions, no I/O.

pub struct Answer {
    pub expr: String,
    /// Grouped for reading, e.g. `1,234.5 km`.
    pub shown: String,
    /// Plain number for the clipboard.
    pub copy: String,
}

struct P<'a> {
    s: &'a [char],
    i: usize,
    ops: u32,
    depth: u32,
}

/// `pct` marks a bare percentage so that `200 + 10%` means 220.
#[derive(Clone, Copy)]
struct V {
    v: f64,
    pct: bool,
}
fn v(v: f64) -> V {
    V { v, pct: false }
}

impl P<'_> {
    fn ws(&mut self) {
        while self.s.get(self.i).is_some_and(|c| c.is_whitespace()) {
            self.i += 1;
        }
    }
    fn peek(&mut self) -> Option<char> {
        self.ws();
        self.s.get(self.i).copied()
    }
    fn eat(&mut self, c: char) -> bool {
        let hit = self.peek() == Some(c);
        self.i += hit as usize;
        hit
    }
    fn word(&mut self, w: &str) -> bool {
        self.ws();
        let n = w.chars().count();
        let hit = self.s[self.i..].iter().take(n).copied().eq(w.chars())
            && !self.s.get(self.i + n).is_some_and(|c| c.is_alphanumeric());
        self.i += if hit { n } else { 0 };
        hit
    }
    fn sum(&mut self) -> Option<V> {
        let mut a = self.product()?;
        loop {
            let sign = if self.eat('+') {
                1.0
            } else if self.eat('-') {
                -1.0
            } else {
                return Some(a);
            };
            self.ops += 1;
            let b = self.product()?;
            let rhs = if b.pct { a.v * b.v } else { b.v };
            a = v(a.v + sign * rhs);
        }
    }
    fn product(&mut self) -> Option<V> {
        let mut a = self.unary()?;
        loop {
            if self.eat('*') || self.word("of") {
                self.ops += 1;
                a = v(a.v * self.unary()?.v);
            } else if self.eat('/') {
                self.ops += 1;
                a = v(a.v / self.unary()?.v);
            } else if self.eat('%') || self.word("mod") {
                self.ops += 1;
                a = v(a.v % self.unary()?.v);
            } else if self.peek().is_some_and(|c| c == '(' || c.is_alphabetic()) {
                self.ops += 1;
                a = v(a.v * self.power()?.v);
            } else {
                return Some(a);
            }
        }
    }
    fn unary(&mut self) -> Option<V> {
        self.depth += 1;
        if self.depth > 100 {
            return None;
        }
        let r = if self.eat('-') {
            self.unary().map(|a| V { v: -a.v, ..a })
        } else if self.eat('+') {
            self.unary()
        } else {
            self.power()
        };
        self.depth -= 1;
        r
    }
    fn power(&mut self) -> Option<V> {
        let base = self.postfix()?;
        if self.eat('^') {
            self.ops += 1;
            return Some(v(base.v.powf(self.unary()?.v)));
        }
        Some(base)
    }
    fn postfix(&mut self) -> Option<V> {
        let mut a = v(self.atom()?);
        loop {
            match self.peek() {
                Some('!') => {
                    if a.v < 0.0 || a.v.fract() != 0.0 || a.v > 170.0 {
                        return None;
                    }
                    a = v((1..=a.v as u32).map(f64::from).product());
                }
                // `%` is a percentage unless an operand follows, when it is modulo.
                Some('%') => {
                    let next = self.s[self.i + 1..].iter().find(|c| !c.is_whitespace());
                    if next.is_some_and(|c| c.is_ascii_digit() || *c == '(' || *c == '.') {
                        return Some(a);
                    }
                    a = V { v: a.v / 100.0, pct: true };
                }
                _ => return Some(a),
            }
            self.i += 1;
            self.ops += 1;
        }
    }
    fn atom(&mut self) -> Option<f64> {
        let c = self.peek()?;
        if c == '(' {
            self.i += 1;
            let r = self.sum()?.v;
            // A missing final bracket is fine while the user is still typing.
            return (self.eat(')') || self.peek().is_none()).then_some(r);
        }
        if c.is_ascii_digit() || c == '.' {
            return self.number();
        }
        if !c.is_alphabetic() {
            return None;
        }
        let start = self.i;
        while self.s.get(self.i).is_some_and(|c| c.is_alphanumeric()) {
            self.i += 1;
        }
        let name: String = self.s[start..self.i].iter().collect();
        match name.as_str() {
            "pi" | "π" => return Some(std::f64::consts::PI),
            "e" => return Some(std::f64::consts::E),
            "tau" => return Some(std::f64::consts::TAU),
            _ => {}
        }
        if self.peek() != Some('(') {
            return None;
        }
        self.ops += 1;
        let x = self.atom()?;
        Some(match name.as_str() {
            "sqrt" => x.sqrt(),
            "cbrt" => x.cbrt(),
            "sin" => x.sin(),
            "cos" => x.cos(),
            "tan" => x.tan(),
            "asin" => x.asin(),
            "acos" => x.acos(),
            "atan" => x.atan(),
            "ln" => x.ln(),
            "log" | "log10" => x.log10(),
            "log2" => x.log2(),
            "exp" => x.exp(),
            "abs" => x.abs(),
            "round" => x.round(),
            "floor" => x.floor(),
            "ceil" => x.ceil(),
            "rad" => x.to_radians(),
            "deg" => x.to_degrees(),
            _ => return None,
        })
    }
    fn number(&mut self) -> Option<f64> {
        if self.s[self.i] == '0' {
            let radix = match self.s.get(self.i + 1) {
                Some('x') => 16,
                Some('b') => 2,
                _ => 0,
            };
            if radix > 0 {
                let start = self.i + 2;
                self.i = start;
                while self.s.get(self.i).is_some_and(|c| c.is_digit(radix)) {
                    self.i += 1;
                }
                let t: String = self.s[start..self.i].iter().collect();
                self.ops += 1;
                return u64::from_str_radix(&t, radix).ok().map(|n| n as f64);
            }
        }
        let mut t = String::new();
        let digit = |c: Option<&char>| c.is_some_and(|c| c.is_ascii_digit());
        while let Some(&c) = self.s.get(self.i) {
            if c.is_ascii_digit() || c == '.' {
                t.push(c);
            } else if c == 'e'
                && (digit(self.s.get(self.i + 1))
                    || (matches!(self.s.get(self.i + 1), Some('-' | '+')) && digit(self.s.get(self.i + 2))))
            {
                t.push('e');
                t.push(self.s[self.i + 1]);
                self.i += 1;
            } else if !(c == ',' && digit(self.s.get(self.i + 1))) {
                break;
            }
            self.i += 1;
        }
        t.parse().ok()
    }
}

/// Returns the value and how many operations it took.
fn parse(s: &str) -> Option<(f64, u32)> {
    let chars: Vec<char> = s
        .to_lowercase()
        .replace("**", "^")
        .chars()
        .map(|c| match c {
            '×' | '·' => '*',
            '÷' => '/',
            '−' | '–' => '-',
            c => c,
        })
        .collect();
    let mut p = P { s: &chars, i: 0, ops: 0, depth: 0 };
    let r = p.sum()?.v;
    (p.peek().is_none() && r.is_finite()).then_some((r, p.ops))
}

pub fn calc(q: &str) -> Option<Answer> {
    let q = q.trim().trim_end_matches('=').trim_start_matches('=').trim();
    if !q.chars().any(|c| c.is_ascii_digit() || c == '(') {
        return None;
    }
    let (r, ops) = parse(q)?;
    (ops > 0).then(|| Answer { expr: q.into(), shown: group(&fmt(r)), copy: fmt(r) })
}

/// Twelve significant digits, so 0.1 + 0.2 reads 0.3.
fn fmt(x: f64) -> String {
    if x == 0.0 {
        return "0".into();
    }
    let mag = x.abs().log10().floor() as i32;
    if !(-9..15).contains(&mag) {
        let s = format!("{x:.9e}");
        let (m, e) = s.split_once('e').unwrap();
        let m = if m.contains('.') { m.trim_end_matches('0').trim_end_matches('.') } else { m };
        return format!("{m}e{e}");
    }
    let s = format!("{:.*}", (11 - mag).clamp(0, 20) as usize, x);
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { &s };
    if s == "-0" { "0".into() } else { s.into() }
}

fn group(s: &str) -> String {
    if s.contains('e') {
        return s.into();
    }
    let (neg, s) = s.strip_prefix('-').map_or(("", s), |r| ("-", r));
    let (int, frac) = s.split_once('.').map_or((s, None), |(a, b)| (a, Some(b)));
    let mut out = String::from(neg);
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

/// (dimension, factor to the base unit, symbol, aliases)
#[rustfmt::skip]
const UNITS: &[(u8, f64, &str, &[&str])] = &[
    (0, 1e-3, "mm", &["mm", "millimeter", "millimetre"]),
    (0, 1e-2, "cm", &["cm", "centimeter", "centimetre"]),
    (0, 1.0, "m", &["m", "meter", "metre"]),
    (0, 1e3, "km", &["km", "kilometer", "kilometre"]),
    (0, 0.0254, "in", &["in", "inch", "inche", "\""]),
    (0, 0.3048, "ft", &["ft", "foot", "feet", "'"]),
    (0, 0.9144, "yd", &["yd", "yard"]),
    (0, 1609.344, "mi", &["mi", "mile"]),
    (0, 1852.0, "nmi", &["nmi"]),
    (1, 1e-6, "mg", &["mg", "milligram"]),
    (1, 1e-3, "g", &["g", "gram"]),
    (1, 1.0, "kg", &["kg", "kilo", "kilogram"]),
    (1, 1e3, "t", &["t", "tonne"]),
    (1, 0.028349523125, "oz", &["oz", "ounce"]),
    (1, 0.45359237, "lb", &["lb", "pound"]),
    (1, 6.35029318, "st", &["st", "stone"]),
    (2, 1e-3, "ml", &["ml", "milliliter", "millilitre"]),
    (2, 1.0, "L", &["l", "liter", "litre"]),
    (2, 0.0147867647813, "tbsp", &["tbsp", "tablespoon"]),
    (2, 0.00492892159375, "tsp", &["tsp", "teaspoon"]),
    (2, 0.2365882365, "cups", &["cup"]),
    (2, 0.0295735295625, "fl oz", &["floz", "fl oz"]),
    (2, 0.473176473, "pt", &["pt", "pint"]),
    (2, 0.946352946, "qt", &["qt", "quart"]),
    (2, 3.785411784, "gal", &["gal", "gallon"]),
    (3, 0.001, "ms", &["ms", "millisecond"]),
    (3, 1.0, "s", &["s", "sec", "second"]),
    (3, 60.0, "min", &["min", "minute"]),
    (3, 3600.0, "h", &["h", "hr", "hour"]),
    (3, 86400.0, "days", &["d", "day"]),
    (3, 604800.0, "weeks", &["week", "wk"]),
    (3, 31557600.0, "years", &["year", "yr"]),
    (4, 1.0, "B", &["b", "byte"]),
    (4, 1e3, "KB", &["kb", "kilobyte"]),
    (4, 1e6, "MB", &["mb", "megabyte"]),
    (4, 1e9, "GB", &["gb", "gigabyte"]),
    (4, 1e12, "TB", &["tb", "terabyte"]),
    (4, 1024.0, "KiB", &["kib"]),
    (4, 1048576.0, "MiB", &["mib"]),
    (4, 1073741824.0, "GiB", &["gib"]),
    (4, 1099511627776.0, "TiB", &["tib"]),
    (5, 1.0, "m/s", &["m/s", "mps"]),
    (5, 1.0 / 3.6, "km/h", &["km/h", "kmh", "kph"]),
    (5, 0.44704, "mph", &["mph", "mi/h"]),
    (5, 1852.0 / 3600.0, "kn", &["kn", "knot"]),
    (6, 1.0, "m²", &["m2", "m²", "sqm"]),
    (6, 0.09290304, "ft²", &["ft2", "ft²", "sqft"]),
    (6, 4046.8564224, "acres", &["acre", "ac"]),
    (6, 1e4, "ha", &["ha", "hectare"]),
    (6, 1e6, "km²", &["km2", "km²"]),
    (6, 2589988.110336, "mi²", &["mi2", "mi²"]),
    (7, 1.0, "J", &["j", "joule"]),
    (7, 4.184, "cal", &["cal", "calorie"]),
    (7, 4184.0, "kcal", &["kcal"]),
    (7, 1e3, "kJ", &["kj"]),
    (7, 3.6e6, "kWh", &["kwh"]),
    // Temperatures carry an offset, handled in `convert`.
    (9, 0.0, "°C", &["c", "°c", "celsius"]),
    (9, 1.0, "°F", &["f", "°f", "fahrenheit"]),
    (9, 2.0, "K", &["k", "kelvin"]),
];

fn unit(name: &str) -> Option<&'static (u8, f64, &'static str, &'static [&'static str])> {
    let find = |n: &str| UNITS.iter().find(|u| u.3.contains(&n));
    find(name).or_else(|| find(name.strip_suffix('s')?))
}

pub fn convert(q: &str) -> Option<Answer> {
    let low = q.trim().to_lowercase();
    let (left, to) = [" to ", " in ", " as ", "="].iter().find_map(|s| {
        let (a, b) = low.rsplit_once(s)?;
        Some((a.trim(), unit(b.trim())?))
    })?;
    // The unit is the longest known suffix of the left side; the rest is the amount.
    let (n, from) = left.char_indices().skip(1).find_map(|(i, _)| {
        let n = parse(left[..i].trim())?.0;
        Some((n, unit(left[i..].trim())?))
    })?;
    if from.0 != to.0 {
        return None;
    }
    let r = if from.0 == 9 {
        let c = match from.1 as u8 {
            0 => n,
            1 => (n - 32.0) / 1.8,
            _ => n - 273.15,
        };
        match to.1 as u8 {
            0 => c,
            1 => c * 1.8 + 32.0,
            _ => c + 273.15,
        }
    } else {
        n * from.1 / to.1
    };
    // Six significant digits is plenty for a conversion.
    let r: f64 = if r.abs() < 1e6 { format!("{r:.5e}").parse().ok()? } else { r };
    Some(Answer {
        expr: format!("{} {}", group(&fmt(n)), from.2),
        shown: format!("{} {}", group(&fmt(r)), to.2),
        copy: fmt(r),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn c(s: &str) -> String {
        calc(s).map_or("-".into(), |a| a.copy)
    }
    fn u(s: &str) -> String {
        convert(s).map_or("-".into(), |a| a.shown)
    }
    #[test]
    fn arithmetic() {
        for (q, want) in [
            ("2+3*4", "14"), ("(2+3)*4", "20"), ("2^3^2", "512"), ("-2^2", "-4"), ("0.1+0.2", "0.3"),
            ("10/4", "2.5"), ("2(3+4)", "14"), ("2pi", "6.28318530718"), ("sqrt(16)+1", "5"), ("5!", "120"),
            ("10 % 3", "1"), ("10 mod 3", "1"), ("15% of 80", "12"), ("200+10%", "220"), ("200-10%", "180"),
            ("50%", "0.5"), ("1,000*2", "2000"), ("0xff+1", "256"), ("2**8", "256"), ("6×7", "42"),
            ("2*(3+4", "14"), ("1e3+1", "1001"), ("2^-1", "0.5"), ("12*3=", "36"), ("5-5", "0"),
            ("2^100", "1.2676506e30"), ("1/3", "0.333333333333"), ("sin(0)", "0"), ("3--2", "5"),
        ] {
            assert_eq!(c(q), want, "{q}");
        }
    }
    #[test]
    fn not_arithmetic() {
        for q in ["", "2024", "7-zip", "c++", "1/0", "pi", "word", "2+", "notepad++", "(", "1.2.3", "171!", "%", "-", "e2e"] {
            assert_eq!(c(q), "-", "{q}");
        }
        assert_eq!(c(&"(".repeat(5000)), "-");
        assert_eq!(c(&"-".repeat(5000)), "-");
    }
    #[test]
    fn grouping() {
        assert_eq!(calc("1000*1234.5").unwrap().shown, "1,234,500");
        assert_eq!(calc("0-123456").unwrap().shown, "-123,456");
    }
    #[test]
    fn units() {
        for (q, want) in [
            ("10 km to mi", "6.21371 mi"), ("72f to c", "22.2222 °C"), ("100 c in f", "212 °F"),
            ("5 feet to cm", "152.4 cm"), ("1 gb to mb", "1,000 MB"), ("2 hours in minutes", "120 min"),
            ("60 mph to km/h", "96.5606 km/h"), ("1 inch to mm", "25.4 mm"), ("-40 c to f", "-40 °F"),
            ("5 in in cm", "12.7 cm"), ("10 km to kg", "-"), ("how to c", "-"), ("2*5 kg to lb", "22.0462 lb"),
        ] {
            assert_eq!(u(q), want, "{q}");
        }
    }
}
