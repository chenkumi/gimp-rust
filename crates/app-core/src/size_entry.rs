//! 尺寸欄位的算式與單位(GIMP 的 `GimpSizeEntry` / `gimp_eeval`):`+ - * /`、括號,數字後可接
//! `px`、`in`、`mm`、`cm`、`pt`、`pc`。未對齊:沒有 `%`、次方與 `2ft3in` 這類連寫。

/// `per_inch` = 欄位的單位每英吋幾個(像素欄位是解析度 ppi,公釐欄位是 25.4);`ppi` 用來換算 `px`。
pub fn evaluate(text: &str, per_inch: f64, ppi: f64) -> Option<f64> {
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut p = Parser { chars: &chars, at: 0, per_inch, ppi, depth: 0 };
    let v = p.sum()?;
    (p.at == chars.len() && v.is_finite()).then_some(v)
}

struct Parser<'a> {
    chars: &'a [char],
    at: usize,
    per_inch: f64,
    ppi: f64,
    depth: u32,
}

impl Parser<'_> {
    fn eat(&mut self, c: char) -> bool {
        let hit = self.chars.get(self.at) == Some(&c);
        self.at += usize::from(hit);
        hit
    }

    fn sum(&mut self) -> Option<f64> {
        let mut v = self.product()?;
        loop {
            if self.eat('+') {
                v += self.product()?;
            } else if self.eat('-') {
                v -= self.product()?;
            } else {
                return Some(v);
            }
        }
    }

    fn product(&mut self) -> Option<f64> {
        let mut v = self.factor()?;
        loop {
            if self.eat('*') {
                v *= self.factor()?;
            } else if self.eat('/') {
                v /= self.factor()?;
            } else {
                return Some(v);
            }
        }
    }

    fn factor(&mut self) -> Option<f64> {
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let v = if self.eat('-') {
            -self.factor()?
        } else if self.eat('(') {
            let v = self.sum()?;
            self.eat(')').then_some(v)?
        } else {
            self.number()?
        };
        self.depth -= 1;
        Some(v)
    }

    fn number(&mut self) -> Option<f64> {
        let take = |p: &mut Self, f: fn(char) -> bool| {
            let start = p.at;
            while p.chars.get(p.at).is_some_and(|&c| f(c)) {
                p.at += 1;
            }
            p.chars[start..p.at].iter().collect::<String>()
        };
        let v: f64 = take(self, |c| c.is_ascii_digit() || c == '.').parse().ok()?;
        let inches = match take(self, |c| c.is_ascii_alphabetic()).as_str() {
            "" => return Some(v),
            "px" => v / self.ppi,
            "in" => v,
            "mm" => v / 25.4,
            "cm" => v / 2.54,
            "pt" => v / 72.0,
            "pc" => v / 6.0,
            _ => return None,
        };
        Some(inches * self.per_inch)
    }
}

#[cfg(test)]
mod tests {
    use super::evaluate;

    #[test]
    fn arithmetic_and_units() {
        assert_eq!(evaluate("1920/2 + 4*(3-1)", 300.0, 300.0), Some(968.0));
        assert_eq!(evaluate("2in", 300.0, 300.0), Some(600.0));
        assert_eq!(evaluate("25.4mm + 30px", 300.0, 300.0), Some(330.0));
        assert_eq!(evaluate("150px", 25.4, 150.0), Some(25.4));
        assert_eq!(evaluate("12+", 300.0, 300.0), None);
        assert_eq!(evaluate("3ft", 300.0, 300.0), None);
    }
}
