//! Formula engine (doc ch. 07): a **load-time compiled** evaluator for
//! controlled expressions.
//!
//! The capability surface is bounded — this is not a general scripting
//! language: arithmetic, comparison, boolean ops, ternary conditionals,
//! builtin functions (min / max / clamp / floor / ceil / abs / round);
//! table lookups and the like are added step by step per the
//! [actual needs of the MVP built-in systems](./07-config-formula).
//!
//! Execution model: string → recursive-descent parse into an AST → variable
//! names resolved against the whitelist into environment indices →
//! [`Formula`]; at run time [`Formula::eval`] reads values by index with zero
//! string lookups.
//!
//! Syntax conventions:
//! - `^` is powf and **right-associative** (`2^3^2 = 512`), binding tighter
//!   than unary minus and not (`-2^2 = -4`, `!x^2 = !(x^2)`); the exponent
//!   side allows a unary minus (`2^-1 = 0.5`);
//! - comparisons and boolean ops yield 1.0 / 0.0; conditions treat "non-zero
//!   as true";
//! - division / modulo with a zero divisor return 0.0 (formula slots may add
//!   stricter rules at the validate layer); `&&` / `||` / ternary all
//!   short-circuit.
//!
//! Boundedness: input ≤ [`MAX_INPUT`] chars, bracket and function nesting
//! ≤ [`MAX_DEPTH`] levels, function and variable names whitelisted only —
//! violations fail at compile time (with position).

/// Formula input length cap (characters).
pub const MAX_INPUT: usize = 512;
/// Bracket / function-argument nesting depth cap.
pub const MAX_DEPTH: u32 = 32;

/// Variable whitelist and environment order for the `formulas.xp_needed` slot.
pub const XP_NEEDED_VARS: &[&str] = &["level", "xp_base", "xp_pow"];

/// Compiled artifact: AST root + variable count. Evaluation is pure
/// arithmetic, no strings involved.
#[derive(Debug, Clone)]
pub struct Formula {
    root: Expr,
    n_vars: usize,
}

impl Formula {
    /// Evaluate following the compile-time variable order. Positions beyond
    /// `env`'s length read as NaN (caller contract: env order must match the
    /// `vars` given to compile).
    pub fn eval(&self, env: &[f64]) -> f64 {
        debug_assert!(
            env.len() >= self.n_vars,
            "公式环境变量数 ({}) 少于编译时的白名单 ({})",
            env.len(),
            self.n_vars
        );
        eval_expr(&self.root, env)
    }

    /// Variable indices the expression actually references (ascending,
    /// deduplicated). For accounting / reproducibility: a custom KPI must
    /// state which metrics it depends on, not just gesture at the whole
    /// whitelist.
    pub fn var_indices(&self) -> Vec<u32> {
        let mut out = Vec::new();
        collect_vars(&self.root, &mut out);
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Recursively collect variable indices appearing in the AST (no evaluation,
/// no short-circuit, full subtree coverage).
fn collect_vars(expr: &Expr, out: &mut Vec<u32>) {
    match expr {
        Expr::Var(i) => out.push(*i),
        Expr::Neg(a) | Expr::Not(a) => collect_vars(a, out),
        Expr::Add(a, b)
        | Expr::Sub(a, b)
        | Expr::Mul(a, b)
        | Expr::Div(a, b)
        | Expr::Rem(a, b)
        | Expr::Pow(a, b)
        | Expr::Lt(a, b)
        | Expr::Le(a, b)
        | Expr::Gt(a, b)
        | Expr::Ge(a, b)
        | Expr::Eq(a, b)
        | Expr::Ne(a, b)
        | Expr::And(a, b)
        | Expr::Or(a, b) => {
            collect_vars(a, out);
            collect_vars(b, out);
        }
        Expr::Ternary(a, b, c) => {
            collect_vars(a, out);
            collect_vars(b, out);
            collect_vars(c, out);
        }
        Expr::Call(_, args) => {
            for arg in args {
                collect_vars(arg, out);
            }
        }
        Expr::Const(_) => {}
    }
}

/// Load-time compile: string → [`Formula`]. On failure returns an error
/// message with position.
pub fn compile(src: &str, vars: &[&str]) -> Result<Formula, String> {
    if src.trim().is_empty() {
        return Err("公式为空".into());
    }
    if src.chars().count() > MAX_INPUT {
        return Err(format!("公式超过 {MAX_INPUT} 字符上限"));
    }
    let chars: Vec<char> = src.chars().collect();
    let mut p = Parser {
        src: &chars,
        pos: 0,
        vars,
        depth: 0,
    };
    let root = p.parse_expr()?;
    p.skip_ws();
    if p.pos < p.src.len() {
        let c = p.src[p.pos];
        if c == '=' {
            return Err(p.err(p.pos, "意外的字符 '='(相等比较请写 '==')"));
        }
        return Err(p.err(p.pos, &format!("意外的字符 {c:?}")));
    }
    Ok(Formula {
        root,
        n_vars: vars.len(),
    })
}

#[derive(Debug, Clone)]
enum Expr {
    Const(f64),
    Var(u32),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Add(Box<Expr>, Box<Expr>),
    Sub(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
    Div(Box<Expr>, Box<Expr>),
    Rem(Box<Expr>, Box<Expr>),
    Pow(Box<Expr>, Box<Expr>),
    Lt(Box<Expr>, Box<Expr>),
    Le(Box<Expr>, Box<Expr>),
    Gt(Box<Expr>, Box<Expr>),
    Ge(Box<Expr>, Box<Expr>),
    Eq(Box<Expr>, Box<Expr>),
    Ne(Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Call(Builtin, Vec<Expr>),
}

/// Intermediate marker for relational ops (assembled inside parse_rel).
enum Op {
    Lt,
    Le,
    Gt,
    Ge,
}

/// Builtin function whitelist (doc ch. 07 capability surface; table lookups
/// etc. added as needed).
#[derive(Debug, Clone, Copy)]
enum Builtin {
    Min,
    Max,
    Clamp,
    Floor,
    Ceil,
    Abs,
    Round,
}

impl Builtin {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "min" => Builtin::Min,
            "max" => Builtin::Max,
            "clamp" => Builtin::Clamp,
            "floor" => Builtin::Floor,
            "ceil" => Builtin::Ceil,
            "abs" => Builtin::Abs,
            "round" => Builtin::Round,
            _ => return None,
        })
    }

    fn arity(self) -> usize {
        match self {
            Builtin::Min | Builtin::Max => 2,
            Builtin::Clamp => 3,
            Builtin::Floor | Builtin::Ceil | Builtin::Abs | Builtin::Round => 1,
        }
    }
}

/// Grammar (lowest to highest precedence):
/// `ternary → or ('?' expr ':' ternary)?` → `or → and ('||' and)*` →
/// `and → eq ('&&' eq)*` → `eq → rel (('=='|'!=') rel)*` →
/// `rel → add (('<'|'<='|'>'|'>=') add)*` → `add → mul (('+'|'-') mul)*` →
/// `mul → unary (('*'|'/'|'%') unary)*` → `unary → ('-'|'!') unary | pow` →
/// `pow → primary ('^' unary)?` (right-assoc) →
/// `primary → number | var | func | (expr)`.
struct Parser<'a> {
    src: &'a [char],
    pos: usize,
    vars: &'a [&'a str],
    depth: u32,
}

impl<'a> Parser<'a> {
    fn err(&self, pos: usize, msg: &str) -> String {
        format!("位置 {}: {msg}", pos + 1)
    }

    fn peek(&self) -> Option<char> {
        self.src.get(self.pos).copied()
    }

    fn bump(&mut self) {
        self.pos += 1;
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.bump();
        }
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn eat2(&mut self, a: char, b: char) -> bool {
        if self.peek() == Some(a) && self.src.get(self.pos + 1) == Some(&b) {
            self.pos += 2;
            true
        } else {
            false
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Result<Expr, String> {
        let cond = self.parse_or()?;
        self.skip_ws();
        if !self.eat('?') {
            return Ok(cond);
        }
        let then_e = self.parse_ternary()?;
        self.skip_ws();
        if !self.eat(':') {
            return Err(self.err(self.pos, "三元表达式缺少 ':'"));
        }
        let else_e = self.parse_ternary()?;
        Ok(Expr::Ternary(
            Box::new(cond),
            Box::new(then_e),
            Box::new(else_e),
        ))
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_and()?;
        loop {
            self.skip_ws();
            if self.eat2('|', '|') {
                let right = self.parse_and()?;
                left = Expr::Or(Box::new(left), Box::new(right));
            } else {
                return Ok(left);
            }
        }
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_eq()?;
        loop {
            self.skip_ws();
            if self.eat2('&', '&') {
                let right = self.parse_eq()?;
                left = Expr::And(Box::new(left), Box::new(right));
            } else {
                return Ok(left);
            }
        }
    }

    fn parse_eq(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_rel()?;
        loop {
            self.skip_ws();
            let is_ne = if self.eat2('=', '=') {
                false
            } else if self.eat2('!', '=') {
                true
            } else {
                return Ok(left);
            };
            let right = self.parse_rel()?;
            left = if is_ne {
                Expr::Ne(Box::new(left), Box::new(right))
            } else {
                Expr::Eq(Box::new(left), Box::new(right))
            };
        }
    }

    fn parse_rel(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_add()?;
        loop {
            self.skip_ws();
            let op = if self.eat2('<', '=') {
                Op::Le
            } else if self.eat2('>', '=') {
                Op::Ge
            } else if self.eat('<') {
                Op::Lt
            } else if self.eat('>') {
                Op::Gt
            } else {
                return Ok(left);
            };
            let right = self.parse_add()?;
            left = match op {
                Op::Lt => Expr::Lt(Box::new(left), Box::new(right)),
                Op::Le => Expr::Le(Box::new(left), Box::new(right)),
                Op::Gt => Expr::Gt(Box::new(left), Box::new(right)),
                Op::Ge => Expr::Ge(Box::new(left), Box::new(right)),
            };
        }
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_mul()?;
        loop {
            self.skip_ws();
            let op = if self.eat('+') {
                '+'
            } else if self.eat('-') {
                '-'
            } else {
                return Ok(left);
            };
            let right = self.parse_mul()?;
            left = match op {
                '+' => Expr::Add(Box::new(left), Box::new(right)),
                _ => Expr::Sub(Box::new(left), Box::new(right)),
            };
        }
    }

    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_unary()?;
        loop {
            self.skip_ws();
            let op = if self.eat('*') {
                '*'
            } else if self.eat('/') {
                '/'
            } else if self.eat('%') {
                '%'
            } else {
                return Ok(left);
            };
            let right = self.parse_unary()?;
            left = match op {
                '*' => Expr::Mul(Box::new(left), Box::new(right)),
                '/' => Expr::Div(Box::new(left), Box::new(right)),
                _ => Expr::Rem(Box::new(left), Box::new(right)),
            };
        }
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        self.skip_ws();
        if self.eat('-') {
            let e = self.parse_unary()?;
            return Ok(Expr::Neg(Box::new(e)));
        }
        if self.eat('!') {
            let e = self.parse_unary()?;
            return Ok(Expr::Not(Box::new(e)));
        }
        self.parse_pow()
    }

    fn parse_pow(&mut self) -> Result<Expr, String> {
        let base = self.parse_primary()?;
        self.skip_ws();
        if self.eat('^') {
            // Right-assoc: the exponent side allows a unary minus and keeps
            // consuming ^
            let exp = self.parse_unary()?;
            return Ok(Expr::Pow(Box::new(base), Box::new(exp)));
        }
        Ok(base)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        self.skip_ws();
        let start = self.pos;
        match self.peek() {
            None => Err(self.err(self.pos, "表达式意外结束")),
            Some(c) if c.is_ascii_digit() || c == '.' => self.parse_number(),
            Some(c) if c.is_ascii_alphabetic() || c == '_' => self.parse_ident(),
            Some('(') => {
                self.bump();
                self.depth += 1;
                if self.depth > MAX_DEPTH {
                    return Err(self.err(start, &format!("嵌套深度超过 {MAX_DEPTH} 层")));
                }
                let e = self.parse_expr()?;
                self.skip_ws();
                if !self.eat(')') {
                    return Err(self.err(self.pos, "缺少右括号 ')'"));
                }
                self.depth -= 1;
                Ok(e)
            }
            Some(c) => Err(self.err(self.pos, &format!("意外的字符 {c:?}"))),
        }
    }

    fn parse_number(&mut self) -> Result<Expr, String> {
        let start = self.pos;
        let mut seen_dot = false;
        while let Some(c) = self.peek() {
            match c {
                '0'..='9' => self.bump(),
                '.' if !seen_dot => {
                    seen_dot = true;
                    self.bump();
                }
                'e' | 'E' => break,
                _ => break,
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            self.bump();
            if matches!(self.peek(), Some('+' | '-')) {
                self.bump();
            }
            let digits_start = self.pos;
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.bump();
            }
            if self.pos == digits_start {
                return Err(self.err(digits_start, "科学计数法的指数缺少数字"));
            }
        }
        let text: String = self.src[start..self.pos].iter().collect();
        let v: f64 = text
            .parse()
            .map_err(|_| self.err(start, &format!("{text:?} 不是合法数字")))?;
        if !v.is_finite() {
            return Err(self.err(start, &format!("{text:?} 超出有限数范围")));
        }
        Ok(Expr::Const(v))
    }

    fn parse_ident(&mut self) -> Result<Expr, String> {
        let start = self.pos;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || c == '_') {
            self.bump();
        }
        let name: String = self.src[start..self.pos].iter().collect();
        self.skip_ws();
        if self.eat('(') {
            return self.parse_call(&name, start);
        }
        self.vars
            .iter()
            .position(|v| *v == name)
            .map(|i| Expr::Var(i as u32))
            .ok_or_else(|| {
                let available = if self.vars.is_empty() {
                    "(该槽位无可用变量)".to_string()
                } else {
                    format!("可用变量: {}", self.vars.join(", "))
                };
                self.err(start, &format!("未知变量 {name:?},{available}"))
            })
    }

    fn parse_call(&mut self, name: &str, start: usize) -> Result<Expr, String> {
        // '(' already consumed
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.err(start, &format!("嵌套深度超过 {MAX_DEPTH} 层")));
        }
        let mut args = Vec::new();
        self.skip_ws();
        if !self.eat(')') {
            loop {
                args.push(self.parse_ternary()?);
                self.skip_ws();
                if self.eat(',') {
                    continue;
                }
                if self.eat(')') {
                    break;
                }
                return Err(self.err(self.pos, "函数实参后应为 ',' 或 ')'"));
            }
        }
        self.depth -= 1;
        let Some(builtin) = Builtin::from_name(name) else {
            return Err(self.err(
                start,
                &format!("未知函数 {name:?}(可用: min, max, clamp, floor, ceil, abs, round)"),
            ));
        };
        if args.len() != builtin.arity() {
            return Err(self.err(
                start,
                &format!(
                    "函数 {} 需要 {} 个实参,实际 {} 个",
                    name,
                    builtin.arity(),
                    args.len()
                ),
            ));
        }
        Ok(Expr::Call(builtin, args))
    }
}

fn truthy(v: f64) -> Option<bool> {
    if v.is_nan() {
        None
    } else {
        Some(v != 0.0)
    }
}

fn eval_expr(e: &Expr, env: &[f64]) -> f64 {
    let ev = |x: &Expr| eval_expr(x, env);
    match e {
        Expr::Const(v) => *v,
        Expr::Var(i) => env.get(*i as usize).copied().unwrap_or(f64::NAN),
        Expr::Neg(x) => -ev(x),
        Expr::Not(x) => match truthy(ev(x)) {
            Some(true) => 0.0,
            Some(false) => 1.0,
            None => f64::NAN,
        },
        Expr::Add(a, b) => ev(a) + ev(b),
        Expr::Sub(a, b) => ev(a) - ev(b),
        Expr::Mul(a, b) => ev(a) * ev(b),
        Expr::Div(a, b) => {
            let d = ev(b);
            if d == 0.0 {
                f64::NAN
            } else {
                ev(a) / d
            }
        }
        Expr::Rem(a, b) => {
            let d = ev(b);
            if d == 0.0 {
                f64::NAN
            } else {
                ev(a) % d
            }
        }
        Expr::Pow(a, b) => ev(a).powf(ev(b)),
        // Comparisons propagate NaN explicitly: Rust's f64 comparisons ignore
        // NaN (always false), which would launder NaN produced by div-by-zero
        // into 0.0; I-016 requires non-finite inputs never be laundered into
        // finite values.
        Expr::Lt(a, b) => nan_compare(ev(a), ev(b), |x, y| x < y),
        Expr::Le(a, b) => nan_compare(ev(a), ev(b), |x, y| x <= y),
        Expr::Gt(a, b) => nan_compare(ev(a), ev(b), |x, y| x > y),
        Expr::Ge(a, b) => nan_compare(ev(a), ev(b), |x, y| x >= y),
        Expr::Eq(a, b) => nan_compare(ev(a), ev(b), |x, y| x == y),
        Expr::Ne(a, b) => nan_compare(ev(a), ev(b), |x, y| x != y),
        Expr::And(a, b) => match truthy(ev(a)) {
            Some(false) => 0.0,
            Some(true) => match truthy(ev(b)) {
                Some(true) => 1.0,
                Some(false) => 0.0,
                None => f64::NAN,
            },
            None => f64::NAN,
        },
        Expr::Or(a, b) => match truthy(ev(a)) {
            Some(true) => 1.0,
            Some(false) => match truthy(ev(b)) {
                Some(true) => 1.0,
                Some(false) => 0.0,
                None => f64::NAN,
            },
            None => f64::NAN,
        },
        Expr::Ternary(c, t, f) => match truthy(ev(c)) {
            Some(true) => ev(t),
            Some(false) => ev(f),
            None => f64::NAN,
        },
        Expr::Call(builtin, args) => {
            let a = |i: usize| eval_expr(&args[i], env);
            match builtin {
                // NaN must propagate explicitly: Rust's f64::min/max ignore
                // NaN (silently laundering values); I-016 requires non-finite
                // inputs never be laundered into finite values by
                // max/min/clamp.
                Builtin::Min => nan_propagate2(a(0), a(1), f64::min),
                Builtin::Max => nan_propagate2(a(0), a(1), f64::max),
                Builtin::Clamp => nan_propagate3(a(0), a(1), a(2)),
                Builtin::Floor => a(0).floor(),
                Builtin::Ceil => a(0).ceil(),
                Builtin::Abs => a(0).abs(),
                Builtin::Round => a(0).round(),
            }
        }
    }
}

/// Explicit NaN propagation for binary ops (f64::min/max ignore NaN on their
/// own, so check first).
fn nan_propagate2(a: f64, b: f64, op: fn(f64, f64) -> f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        op(a, b)
    }
}

/// Explicit NaN propagation for clamp(x, lo, hi) (any NaN operand → NaN).
fn nan_propagate3(x: f64, lo: f64, hi: f64) -> f64 {
    if x.is_nan() || lo.is_nan() || hi.is_nan() {
        f64::NAN
    } else {
        x.max(lo).min(hi)
    }
}

fn bool_as_f64(b: bool) -> f64 {
    if b {
        1.0
    } else {
        0.0
    }
}

/// Explicit NaN propagation for comparisons (same rule as
/// [`nan_propagate2`]): any NaN operand → NaN; never launder NaN into
/// 0.0/1.0.
fn nan_compare(a: f64, b: f64, op: fn(f64, f64) -> bool) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        bool_as_f64(op(a, b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_str(src: &str) -> f64 {
        compile(src, &["level", "xp_base", "xp_pow"])
            .unwrap_or_else(|e| panic!("{src:?} 编译失败: {e}"))
            .eval(&[3.0, 60.0, 1.3])
    }

    #[test]
    fn operator_precedence_arithmetic() {
        assert_eq!(eval_str("2+3*4"), 14.0);
        assert_eq!(eval_str("10-2-3"), 5.0); // left-assoc
        assert_eq!(eval_str("(2+3)*4"), 20.0);
        assert_eq!(eval_str("7/2"), 3.5);
        assert_eq!(eval_str("7%2"), 1.0);
        assert_eq!(eval_str("2*3^2"), 18.0); // pow binds tighter than mul
    }

    #[test]
    fn power_right_assoc_and_unary_minus() {
        assert_eq!(eval_str("2^3^2"), 512.0);
        assert_eq!(eval_str("-2^2"), -4.0); // pow binds tighter than unary minus
        assert_eq!(eval_str("(-2)^2"), 4.0);
        assert_eq!(eval_str("2^-1"), 0.5);
    }

    #[test]
    fn comparison_and_boolean_ops() {
        assert_eq!(eval_str("1+1 == 2"), 1.0);
        assert_eq!(eval_str("xp_base != 60"), 0.0);
        assert_eq!(eval_str("level >= 3"), 1.0);
        assert_eq!(eval_str("level < 3 && xp_base > 50"), 0.0);
        assert_eq!(eval_str("level < 3 || xp_base > 50"), 1.0);
        assert_eq!(eval_str("!(level == 3)"), 0.0);
    }

    #[test]
    fn ternary_short_circuit() {
        assert_eq!(eval_str("level > 2 ? 10 : 20"), 10.0);
        assert_eq!(eval_str("1 ? 2 ? 3 : 4 : 5"), 3.0); // nested
        assert_eq!(eval_str("1 ? 2 : 3 ? 4 : 5"), 2.0); // else branch right-assoc
                                                        // The ternary takes only the selected branch (a dropped div-by-zero
                                                        // branch not affecting the result proves short-circuit)
        assert_eq!(eval_str("1 ? 7 : 1/0"), 7.0);
        assert_eq!(eval_str("0 ? 1/0 : 7"), 7.0);
    }

    #[test]
    fn builtin_functions() {
        assert_eq!(eval_str("min(3, 4)"), 3.0);
        assert_eq!(eval_str("max(3, 4)"), 4.0);
        assert_eq!(eval_str("clamp(5, 1, 3)"), 3.0);
        assert_eq!(eval_str("clamp(0.5, 1, 3)"), 1.0);
        assert_eq!(eval_str("floor(2.7)"), 2.0);
        assert_eq!(eval_str("ceil(2.1)"), 3.0);
        assert_eq!(eval_str("abs(-2.5)"), 2.5);
        assert_eq!(eval_str("round(2.5)"), 3.0); // round half away from zero (Rust std)
        assert_eq!(eval_str("max(1, min(2, 3))"), 2.0);
    }

    #[test]
    fn variables_indexed_by_whitelist() {
        let f = compile("xp_base * level", XP_NEEDED_VARS).unwrap();
        assert_eq!(f.eval(&[2.0, 60.0, 1.3]), 120.0);
        assert_eq!(f.eval(&[5.0, 10.0, 1.3]), 50.0);
    }

    #[test]
    fn default_formulas_match_closed_form() {
        // Golden line: the default formula "xp_base * level ^ xp_pow" must
        // reproduce every bit of
        // (xp_base as f64 * (level as f64).powf(xp_pow)) as i64
        for level in 1..200u32 {
            for xp_pow in [1.0, 1.3, 2.0] {
                let f = compile("xp_base * level ^ xp_pow", XP_NEEDED_VARS).unwrap();
                let got = f.eval(&[level as f64, 60.0, xp_pow]) as i64;
                let want = (60f64 * (level as f64).powf(xp_pow)) as i64;
                assert_eq!(got, want, "level={level} xp_pow={xp_pow}");
            }
        }
    }

    #[test]
    fn div_by_zero_returns_nan_propagates() {
        // I-016: div-by-zero / non-finite inputs are explicit NaN, never
        // laundered into finite values
        assert!(eval_str("1/0").is_nan());
        assert!(eval_str("5%0").is_nan());
        assert!(eval_str("1/0 + 5").is_nan());
        assert!(eval_str("max(1/0, 5)").is_nan());
        assert!(eval_str("clamp(1/0, 0, 1)").is_nan());
        // 2026-11-06 audit finding: comparisons propagate NaN explicitly.
        // The old path `1/0 > 0` had `NaN > 0` always false, laundering it
        // into 0.0; it must now stay NaN.
        assert!(eval_str("1/0 > 0").is_nan());
        assert!(eval_str("1/0 >= 0").is_nan());
        assert!(eval_str("1/0 < 0").is_nan());
        assert!(eval_str("1/0 <= 0").is_nan());
        assert!(eval_str("1/0 == 0").is_nan());
        assert!(eval_str("1/0 != 0").is_nan());
        assert!(eval_str("(1/0 > 0) + 1").is_nan());
    }

    /// 2026-11-06 audit finding: NaN produced by comparisons must not be
    /// laundered back into a valid value when used as a logical condition.
    /// Every NOT/AND/OR/ternary path must preserve the missing semantics.
    #[test]
    fn nan_condition_remains_nan_in_logic_gates() {
        assert!(eval_str("!(1/0 > 0)").is_nan());
        assert!(eval_str("(1/0 > 0) && 1").is_nan());
        assert!(eval_str("1 && (1/0 > 0)").is_nan());
        assert!(eval_str("(1/0 > 0) || 0").is_nan());
        assert!(eval_str("0 || (1/0 > 0)").is_nan());
        assert!(eval_str("(1/0 > 0) ? 1 : 0").is_nan());

        // A NaN condition keeps the whole ternary missing; deterministic
        // branches still short-circuit
        assert!(eval_str("(1/0 > 0) && 1 ? 4 : 5").is_nan());
        assert_eq!(eval_str("0 || 1 ? 6 : 1/0"), 6.0);
    }

    #[test]
    fn unknown_variable_error_with_suggestions() {
        let e = compile("xp_base * atk", XP_NEEDED_VARS).unwrap_err();
        assert!(e.contains("未知变量"), "{e}");
        assert!(e.contains("atk"), "{e}");
        assert!(e.contains("位置"), "{e}");
        assert!(e.contains("level"), "{e}");
    }

    #[test]
    fn unknown_function_and_arity_error() {
        let e = compile("foo(1)", XP_NEEDED_VARS).unwrap_err();
        assert!(e.contains("未知函数"), "{e}");
        let e = compile("min(1)", XP_NEEDED_VARS).unwrap_err();
        assert!(e.contains("实参"), "{e}");
        let e = compile("clamp(1, 2)", XP_NEEDED_VARS).unwrap_err();
        assert!(e.contains("实参"), "{e}");
    }

    #[test]
    fn unbalanced_paren_and_dangling_token_error() {
        assert!(compile("1 +", XP_NEEDED_VARS).is_err());
        assert!(compile("(1 + 2", XP_NEEDED_VARS)
            .unwrap_err()
            .contains("右括号"));
        assert!(compile("1 + 2)", XP_NEEDED_VARS)
            .unwrap_err()
            .contains("意外的字符"));
        assert!(compile("1 ? 2", XP_NEEDED_VARS)
            .unwrap_err()
            .contains("':'"));
        assert!(compile("1 = 2", XP_NEEDED_VARS)
            .unwrap_err()
            .contains("'=='"));
        assert!(compile("", XP_NEEDED_VARS).is_err());
        assert!(compile("   ", XP_NEEDED_VARS).unwrap_err().contains("为空"));
    }

    #[test]
    fn depth_and_length_bounded() {
        let deep = format!(
            "{}1{}",
            "(".repeat(MAX_DEPTH as usize + 1),
            ")".repeat(MAX_DEPTH as usize + 1)
        );
        assert!(compile(&deep, XP_NEEDED_VARS)
            .unwrap_err()
            .contains("嵌套深度"));
        // Just within the cap passes
        let ok = format!(
            "{}1{}",
            "(".repeat(MAX_DEPTH as usize),
            ")".repeat(MAX_DEPTH as usize)
        );
        assert!(compile(&ok, XP_NEEDED_VARS).is_ok());

        let long = format!("{}1", "1+".repeat(MAX_INPUT)); // one char over
        assert!(compile(&long, XP_NEEDED_VARS).unwrap_err().contains("上限"));
    }

    #[test]
    fn invalid_number_error() {
        assert!(compile("1.2.3", XP_NEEDED_VARS)
            .unwrap_err()
            .contains("意外的字符"));
        assert!(compile("1e", XP_NEEDED_VARS).unwrap_err().contains("指数"));
        assert!(compile("1e999", XP_NEEDED_VARS)
            .unwrap_err()
            .contains("范围"));
        assert!(compile(".", XP_NEEDED_VARS)
            .unwrap_err()
            .contains("不是合法数字"));
    }

    #[test]
    fn repeated_eval_deterministic() {
        let f = compile("xp_base * level ^ xp_pow", XP_NEEDED_VARS).unwrap();
        let env = [7.0, 60.0, 1.3];
        let a = f.eval(&env);
        let b = f.eval(&env);
        assert_eq!(a.to_bits(), b.to_bits());
    }
}
