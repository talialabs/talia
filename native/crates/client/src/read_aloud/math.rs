//! A TeX formula in words, the way the web app's voice says it (Speech Rule Engine's `ClearSpeak`
//! of what `KaTeX` renders, `speakTex` in upstream's `readAloud.ts`). The engine is a large
//! JavaScript library; here the common part of its wording is written out. A formula outside that
//! part gets no words and is read as its source, so what is said is never a guess: every case in
//! `tests/upstream/expected/read_aloud_words.json` is either the engine's own words or none.

/// A formula as read: none when this module cannot say it as the web app would.
#[must_use]
pub fn words(tex: &str) -> Option<String> {
    let mut parser = Parser {
        letters: tex.chars().collect(),
        at: 0,
        depth: 0,
    };
    let nodes = parser.sequence(None)?;
    if nodes.is_empty() {
        return None;
    }
    let mut said = Said::default();
    said.sequence(&nodes)?;
    Some(said.words.join(" "))
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Number(String),
    /// A letter, Latin or Greek, as it is said.
    Letter(String),
    /// A named constant or set, said as is; never a function.
    Name(String),
    /// A relation or another sign between two things.
    Sign(&'static str),
    /// `+` and `-`: what they are said as depends on what is before them.
    Plus,
    Minus,
    PlusMinus,
    Open(char),
    Close(char),
    Bar,
    Prime,
    Group(Vec<Node>),
    Script {
        base: Box<Node>,
        low: Option<Vec<Node>>,
        high: Option<Vec<Node>>,
    },
    /// A power of what a bracket closed.
    Raised(Vec<Node>),
    Fraction(Vec<Node>, Vec<Node>),
    Root(Option<Vec<Node>>, Vec<Node>),
    /// `\sin` and its like.
    Function(&'static str),
    /// `\sum`, `\int`, `\lim` and their like.
    Big(&'static str),
    Text(String),
}

struct Parser {
    letters: Vec<char>,
    at: usize,
    depth: u8,
}

const GREEK: [(&str, &str); 40] = [
    ("alpha", "alpha"),
    ("beta", "beta"),
    ("gamma", "gamma"),
    ("delta", "delta"),
    ("epsilon", "epsilon"),
    ("varepsilon", "epsilon"),
    ("zeta", "zeta"),
    ("eta", "eta"),
    ("theta", "theta"),
    ("vartheta", "theta"),
    ("iota", "iota"),
    ("kappa", "kappa"),
    ("lambda", "lamda"),
    ("mu", "mu"),
    ("nu", "nu"),
    ("xi", "xi"),
    ("pi", "pi"),
    ("rho", "rho"),
    ("sigma", "sigma"),
    ("tau", "tau"),
    ("upsilon", "upsilon"),
    ("phi", "phi"),
    ("varphi", "phi"),
    ("chi", "chi"),
    ("psi", "psi"),
    ("omega", "omega"),
    ("Gamma", "normal Gamma"),
    ("Delta", "normal triangle"),
    ("Theta", "normal Theta"),
    ("Lambda", "normal Lamda"),
    ("Xi", "normal Xi"),
    ("Pi", "normal Pi"),
    ("Sigma", "normal Sigma"),
    ("Phi", "normal Phi"),
    ("Psi", "normal Psi"),
    ("Omega", "normal Omega"),
    ("infty", "normal infinity"),
    ("partial", "partial differential"),
    ("nabla", "nabla"),
    ("ell", "normal script l"),
];

const SIGNS: [(&str, &str); 36] = [
    ("le", "is less than or equal to"),
    ("leq", "is less than or equal to"),
    ("ge", "is greater than or equal to"),
    ("geq", "is greater than or equal to"),
    ("ne", "is not equal to"),
    ("neq", "is not equal to"),
    ("approx", "almost equals"),
    ("equiv", "is identical to"),
    ("ll", "is much less than"),
    ("gg", "is much greater than"),
    ("times", "times"),
    ("cdot", "times"),
    ("div", "divided by"),
    ("to", "right arrow"),
    ("rightarrow", "right arrow"),
    ("mapsto", "right arrow from bar"),
    ("Rightarrow", "right double arrow"),
    ("implies", "long right double arrow"),
    ("iff", "long left right double arrow"),
    ("in", "is a member of"),
    ("notin", "is not a member of"),
    ("subset", "subset of"),
    ("subseteq", "subset of or equal to"),
    ("cup", "union"),
    ("cap", "intersection"),
    ("land", "and"),
    ("lor", "or"),
    ("neg", "not sign"),
    ("mid", "divides"),
    ("forall", "for all"),
    ("exists", "there exists"),
    ("ldots", "dot dot dot"),
    ("cdots", "dot dot dot"),
    ("dots", "dot dot dot"),
    ("sim", "tilde"),
    ("emptyset", "normal empty set"),
];

const FUNCTIONS: [(&str, &str); 9] = [
    ("sin", "sine"),
    ("cos", "cosine"),
    ("tan", "tangent"),
    ("log", "log"),
    ("ln", "l n"),
    ("exp", "exp"),
    ("det", "determinant"),
    ("max", "max"),
    ("min", "min"),
];

impl Parser {
    fn next(&mut self) -> Option<char> {
        let letter = self.letters.get(self.at).copied();
        self.at += 1;
        letter
    }

    fn peek(&self) -> Option<char> {
        self.letters.get(self.at).copied()
    }

    fn blanks(&mut self) {
        while self.peek().is_some_and(|c| c.is_whitespace() || c == '~') {
            self.at += 1;
        }
    }

    /// The nodes up to `end`, or to the end of the formula.
    fn sequence(&mut self, end: Option<char>) -> Option<Vec<Node>> {
        let mut nodes: Vec<Node> = Vec::new();
        loop {
            self.blanks();
            let Some(letter) = self.peek() else {
                return end.is_none().then_some(nodes);
            };
            if Some(letter) == end {
                self.at += 1;
                return Some(nodes);
            }
            match letter {
                '^' | '_' => {
                    self.at += 1;
                    let script = self.argument()?;
                    let base = nodes.pop()?;
                    if matches!(base, Node::Close(_)) {
                        if letter != '^' || base != Node::Close(')') {
                            return None;
                        }
                        nodes.push(base);
                        nodes.push(Node::Raised(script));
                    } else {
                        nodes.push(scripted(base, letter == '^', script)?);
                    }
                }
                _ => {
                    if let Some(node) = self.node()? {
                        nodes.push(node);
                    }
                }
            }
        }
    }

    /// What a command or a script takes: a braced group, or one thing.
    fn argument(&mut self) -> Option<Vec<Node>> {
        self.blanks();
        if self.peek()? == '{' {
            self.at += 1;
            return self.deeper(|parser| parser.sequence(Some('}')));
        }
        // Without braces a script takes one digit, not the whole number.
        if self.peek()?.is_ascii_digit() {
            let digit = self.next()?;
            return Some(vec![Node::Number(digit.to_string())]);
        }
        Some(vec![self.deeper(Self::node)??])
    }

    fn deeper<T>(&mut self, read: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        if self.depth >= 24 {
            return None;
        }
        self.depth += 1;
        let out = read(self);
        self.depth -= 1;
        out
    }

    /// The braced words of `\text` and its like, as written.
    fn raw(&mut self) -> Option<String> {
        self.blanks();
        if self.next()? != '{' {
            return None;
        }
        let mut words = String::new();
        loop {
            match self.next()? {
                '}' => return Some(words),
                '{' | '\\' | '$' => return None,
                letter => words.push(letter),
            }
        }
    }

    /// The next node; none within for a space.
    #[expect(
        clippy::option_option,
        reason = "outer: cannot be said; inner: nothing"
    )]
    fn node(&mut self) -> Option<Option<Node>> {
        self.blanks();
        let letter = self.next()?;
        let node = match letter {
            '0'..='9' => {
                let mut number = letter.to_string();
                loop {
                    // TeX takes digits with spaces between as one number.
                    let before = self.at;
                    self.blanks();
                    let Some(next) = self.peek() else { break };
                    let decimal = next == '.'
                        && self
                            .letters
                            .get(self.at + 1)
                            .is_some_and(char::is_ascii_digit);
                    if !next.is_ascii_digit() && !decimal {
                        self.at = before;
                        break;
                    }
                    number.push(next);
                    self.at += 1;
                }
                Node::Number(number)
            }
            'a'..='z' | 'A'..='Z' => Node::Letter(letter.to_string()),
            '+' => Node::Plus,
            '-' => Node::Minus,
            '=' => Node::Sign("equals"),
            '<' => Node::Sign("is less than"),
            '>' => Node::Sign("is greater than"),
            ',' => Node::Sign("comma"),
            '!' => Node::Sign("factorial"),
            '/' => Node::Sign("divided by"),
            ':' => Node::Sign("colon"),
            '(' | '[' => Node::Open(letter),
            ')' | ']' => Node::Close(letter),
            '|' => Node::Bar,
            '\'' => Node::Prime,
            '{' => {
                let inner = self.deeper(|parser| parser.sequence(Some('}')))?;
                if inner.iter().any(|node| matches!(node, Node::Open(_))) {
                    return None;
                }
                Node::Group(inner)
            }
            '\\' => return self.command(),
            _ => return None,
        };
        Some(Some(node))
    }

    #[expect(
        clippy::option_option,
        reason = "outer: cannot be said; inner: nothing"
    )]
    fn command(&mut self) -> Option<Option<Node>> {
        let mut name = String::new();
        while let Some(letter) = self.peek().filter(char::is_ascii_alphabetic) {
            name.push(letter);
            self.at += 1;
        }
        if name.is_empty() {
            return match self.next()? {
                ',' | ';' | ':' | '!' | ' ' => Some(None),
                '%' => Some(Some(Node::Sign("percent sign"))),
                '$' => Some(Some(Node::Name("normal dollar sign".to_owned()))),
                _ => None,
            };
        }
        if let Some((_, said)) = GREEK.iter().find(|(one, _)| *one == name) {
            // Infinity and its like are never a function's name.
            let node = if matches!(name.as_str(), "infty" | "partial" | "nabla") {
                Node::Name((*said).to_owned())
            } else {
                Node::Letter((*said).to_owned())
            };
            return Some(Some(node));
        }
        if let Some((_, said)) = SIGNS.iter().find(|(one, _)| *one == name) {
            let dots = *said == "dot dot dot";
            return Some(Some(if dots {
                Node::Name((*said).to_owned())
            } else {
                Node::Sign(said)
            }));
        }
        if let Some((_, said)) = FUNCTIONS.iter().find(|(one, _)| *one == name) {
            return Some(Some(Node::Function(said)));
        }
        let node = match name.as_str() {
            "quad" | "qquad" | "left" | "right" | "displaystyle" => return Some(None),
            "pm" => Node::PlusMinus,
            "sum" => Node::Big("sum"),
            "prod" => Node::Big("product"),
            "int" => Node::Big("integral"),
            "lim" => Node::Big("lim"),
            "frac" | "dfrac" | "tfrac" => {
                let over = self.argument()?;
                Node::Fraction(over, self.argument()?)
            }
            "sqrt" => {
                self.blanks();
                let index = if self.peek()? == '[' {
                    self.at += 1;
                    Some(self.deeper(|parser| parser.sequence(Some(']')))?)
                } else {
                    None
                };
                Node::Root(index, self.argument()?)
            }
            "text" | "textrm" => Node::Text(self.raw()?.trim().to_owned()),
            "mathrm" => {
                let words = self.raw()?;
                if words.is_empty() || !words.chars().all(|c| c.is_ascii_alphabetic()) {
                    return None;
                }
                let said: Vec<String> = words.chars().map(|c| format!("normal {c}")).collect();
                Node::Name(said.join(" "))
            }
            "mathbb" => Node::Name(
                match self.raw()?.as_str() {
                    "R" => "the real numbers",
                    "N" => "the natural numbers",
                    "Z" => "the integers",
                    "Q" => "the rational numbers",
                    "C" => "the complex numbers",
                    _ => return None,
                }
                .to_owned(),
            ),
            "hat" | "tilde" | "dot" => {
                let [Node::Letter(letter)] = &*self.argument()? else {
                    return None;
                };
                let mark = if name == "dot" { "dot above" } else { &name };
                Node::Name(format!("{letter} {mark}"))
            }
            _ => return None,
        };
        Some(Some(node))
    }
}

/// `base` with a subscript or a superscript.
fn scripted(base: Node, high: bool, script: Vec<Node>) -> Option<Node> {
    let (base, mut low, mut above) = match base {
        Node::Script { base, low, high } => (base, low, high),
        base => (Box::new(base), None, None),
    };
    let slot = if high { &mut above } else { &mut low };
    if slot.is_some() {
        return None;
    }
    *slot = Some(script);
    Some(Node::Script {
        base,
        low,
        high: above,
    })
}

/// One thing with no parts.
fn atom(node: &Node) -> bool {
    matches!(node, Node::Number(_) | Node::Letter(_))
}

fn single(nodes: &[Node]) -> Option<&Node> {
    match nodes {
        [one] if atom(one) => Some(one),
        _ => None,
    }
}

const fn closing(open: char) -> char {
    if open == '(' { ')' } else { ']' }
}

/// Where the bracket that `nodes` starts with is closed.
fn matching(nodes: &[Node]) -> Option<usize> {
    let mut open = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        match node {
            Node::Open(letter) => open.push(*letter),
            Node::Close(letter) => {
                let wanted = closing(open.pop()?);
                if open.is_empty() {
                    // A half-open interval.
                    return matches!(letter, ')' | ']').then_some(index);
                }
                if wanted != *letter {
                    return None;
                }
            }
            _ => {}
        }
    }
    None
}

/// Letters whose bracket is what they are a function of, whatever stands in it.
fn functional(letter: &str) -> bool {
    matches!(
        letter,
        "f" | "g" | "h" | "T" | "O" | "o" | "P" | "normal Theta" | "normal Omega"
    )
}

/// A side of a fraction said as "a over b".
fn short(nodes: &[Node]) -> bool {
    match nodes {
        [one] => atom(one),
        [one, two] => atom(one) && matches!(two, Node::Letter(letter) if !functional(letter)),
        [
            Node::Letter(name),
            Node::Open('('),
            argument,
            Node::Close(')'),
        ] => functional(name) && atom(argument),
        _ => false,
    }
}

/// A side of a fraction that makes the engine say "the fraction with numerator".
fn long(nodes: &[Node]) -> bool {
    nodes.iter().enumerate().any(|(index, node)| {
        matches!(node, Node::Script { .. } | Node::Root(..))
            || index > 0 && matches!(node, Node::Plus | Node::Minus | Node::PlusMinus)
    })
}

fn integer(nodes: &[Node]) -> Option<u32> {
    match nodes {
        [Node::Number(number)] => number.parse().ok(),
        _ => None,
    }
}

const SMALL: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const PARTS: [&str; 11] = [
    "", "first", "half", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth",
];

/// `11th`, `21st`.
fn nth(number: u32) -> String {
    let end = match (number % 10, number % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{number}{end}")
}

/// A fraction of two small numbers: "two thirds".
fn ratio(over: &[Node], under: &[Node]) -> Option<String> {
    let (over, under) = (integer(over)?, integer(under)?);
    if !(1..20).contains(&over) || !(2..=10).contains(&under) {
        return None;
    }
    let top = SMALL[over as usize];
    let part = PARTS[under as usize];
    Some(match (over, under) {
        (1, _) => format!("{top} {part}"),
        (_, 2) => format!("{top} halves"),
        _ => format!("{top} {part}s"),
    })
}

#[derive(Default)]
struct Said {
    words: Vec<String>,
}

impl Said {
    fn say(&mut self, words: impl Into<String>) {
        self.words.push(words.into());
    }

    fn sequence(&mut self, nodes: &[Node]) -> Option<()> {
        let mut at = 0;
        // Whether what was said last is a thing, so that a minus after it takes away.
        let mut after_thing = false;
        // Whether it is one that a bracket after it multiplies.
        let mut bracket_before = false;
        let mut fraction_before = false;
        // Whether brackets were just said, so that a thing after them multiplies.
        let mut closed = false;
        while at < nodes.len() {
            let rest = &nodes[at..];
            let node = &rest[0];
            let mut taken = 1;
            let thing = !matches!(
                node,
                Node::Sign(_)
                    | Node::Plus
                    | Node::Minus
                    | Node::PlusMinus
                    | Node::Open(_)
                    | Node::Big(_)
                    | Node::Function(_)
            ) || matches!(node, Node::Sign("factorial" | "percent sign"));
            if closed && matches!(node, Node::Number(_) | Node::Letter(_)) {
                self.say("times");
            }
            match node {
                Node::Number(number) => {
                    // A whole number before a fraction of numbers: "2 and one half".
                    if let Some(Node::Fraction(over, under)) = rest.get(1) {
                        if number.contains('.') || ratio(over, under).is_none() {
                            return None;
                        }
                        self.say(number.as_str());
                        self.say("and");
                    } else {
                        self.say(number.as_str());
                    }
                }
                Node::Letter(name) => {
                    self.say(name.as_str());
                    taken += self.application(name, &rest[1..])?;
                }
                Node::Name(words) | Node::Text(words) => self.say(words.as_str()),
                Node::Sign(words) => self.say(*words),
                Node::Plus => self.say(if after_thing { "plus" } else { "positive" }),
                Node::Minus => self.say(if after_thing { "minus" } else { "negative" }),
                Node::PlusMinus => self.say("plus or minus"),
                // A number's prime is a length in feet.
                Node::Prime => return None,
                Node::Open(open) => {
                    if bracket_before || fraction_before {
                        self.say("times");
                    }
                    let close = matching(rest)?;
                    taken = close + 1;
                    self.bracketed(*open, &rest[1..close], &rest[close])?;
                }
                Node::Close(_) => return None,
                Node::Bar => {
                    let close = rest[1..].iter().position(|node| *node == Node::Bar)?;
                    let inner = &rest[1..=close];
                    if inner.iter().any(|node| matches!(node, Node::Sign(_))) {
                        return None;
                    }
                    self.say("the absolute value of");
                    self.sequence(inner)?;
                    taken = close + 2;
                }
                Node::Group(inner) => self.sequence(inner)?,
                Node::Script { base, low, high } => {
                    if let Node::Big(name) = **base {
                        self.big(name, low.as_deref(), high.as_deref())?;
                        after_thing = false;
                        bracket_before = false;
                        fraction_before = false;
                        closed = false;
                        at += 1;
                        continue;
                    }
                    if let Node::Function(name) = **base {
                        taken +=
                            self.function(name, low.as_deref(), high.as_deref(), &rest[1..])?;
                    } else {
                        self.scripted(base, low.as_deref(), high.as_deref())?;
                        // `f_1(x)`: what is said of its bracket is not written out here.
                        if matches!(rest.get(1), Some(Node::Open(_))) {
                            return None;
                        }
                    }
                }
                Node::Raised(high) => self.power(high)?,
                Node::Fraction(over, under) => self.fraction(over, under)?,
                Node::Root(index, inner) => {
                    match index.as_deref() {
                        None => self.say("the square root of"),
                        Some([Node::Number(n)]) if n == "3" => self.say("the cube root of"),
                        Some([Node::Letter(n)]) => self.say(format!("the {n}-th root of")),
                        _ => return None,
                    }
                    self.sequence(inner)?;
                }
                Node::Function(name) => {
                    taken += self.function(name, None, None, &rest[1..])?;
                }
                Node::Big(name) => self.say(match *name {
                    "integral" => "the integral of",
                    _ => return None,
                }),
            }
            // The engine takes a plus after a factorial as a sign of what follows.
            after_thing = (thing || taken > 1) && *node != Node::Sign("factorial");
            bracket_before = matches!(node, Node::Number(_) | Node::Open('('));
            fraction_before = matches!(node, Node::Fraction(..));
            closed = matches!(node, Node::Open(_))
                && self
                    .words
                    .last()
                    .is_some_and(|last| last.starts_with("close "));
            at += taken;
        }
        Some(())
    }

    /// What a letter does with the bracket after it; how many nodes that took.
    fn application(&mut self, name: &str, after: &[Node]) -> Option<usize> {
        let primes = after
            .iter()
            .take_while(|node| **node == Node::Prime)
            .count();
        let after = &after[primes..];
        for _ in 0..primes {
            self.say("prime");
        }
        if functional(name)
            && after
                .first()
                .is_some_and(|next| atom(next) || matches!(next, Node::Script { .. }))
        {
            return None;
        }
        let Some(Node::Open(open)) = after.first() else {
            return Some(primes);
        };
        let close = matching(after)?;
        let inner = &after[1..close];
        let round = *open == '(' && after[close] == Node::Close(')');
        if !round && !(single(inner).is_some() && after[close] == Node::Close(']')) {
            return None;
        }
        if single(inner).is_some() || matches!(inner, [Node::Function(_), one] if atom(one)) {
            self.say("of");
            self.sequence(inner)?;
        } else if functional(name) || inner.contains(&Node::Sign("comma")) {
            self.say("of");
            self.bracketed('(', inner, &after[close])?;
        } else if matches!(name, "n" | "c") {
            self.say("times");
            self.bracketed('(', inner, &after[close])?;
        } else {
            return None;
        }
        Some(primes + close + 1)
    }

    fn bracketed(&mut self, open: char, inner: &[Node], close: &Node) -> Option<()> {
        let Node::Close(close) = close else {
            return None;
        };
        // Brackets around one thing are not said.
        if open == '(' && *close == ')' && single(inner).is_some() {
            // Not around a function's letter.
            if matches!(inner, [Node::Letter(name)] if functional(name)) {
                return None;
            }
            return self.sequence(inner);
        }
        // Around a product of letters they sometimes are.
        if inner.iter().all(atom) {
            return None;
        }
        self.say(if open == '(' {
            "open paren"
        } else {
            "open bracket"
        });
        self.sequence(inner)?;
        self.say(if *close == ')' {
            "close paren"
        } else {
            "close bracket"
        });
        Some(())
    }

    fn fraction(&mut self, over: &[Node], under: &[Node]) -> Option<()> {
        if over
            .iter()
            .chain(under)
            .any(|n| matches!(n, Node::Fraction(..)))
        {
            return None;
        }
        if integer(under) == Some(1) {
            return None;
        }
        if let Some(words) = ratio(over, under) {
            self.say(words);
        } else if short(over) && short(under) {
            self.sequence(over)?;
            self.say("over");
            self.sequence(under)?;
        } else if long(over) || long(under) {
            self.say("the fraction with numerator");
            self.sequence(over)?;
            self.say("and denominator");
            self.sequence(under)?;
        } else {
            return None;
        }
        Some(())
    }

    fn scripted(&mut self, base: &Node, low: Option<&[Node]>, high: Option<&[Node]>) -> Option<()> {
        match base {
            // A power of a function's letter is read in several other ways.
            Node::Letter(name) if high.is_some() && functional(name) => return None,
            Node::Letter(name) | Node::Name(name) => self.say(name.as_str()),
            Node::Number(number) if low.is_none() => self.say(number.as_str()),
            Node::Root(None, _) if low.is_none() => self.sequence(std::slice::from_ref(base))?,
            _ => return None,
        }
        if let Some(low) = low {
            let plain = low
                .iter()
                .all(|node| atom(node) || matches!(node, Node::Plus | Node::Minus | Node::Text(_)));
            let function = matches!(low, [Node::Function("max")]);
            if !plain && !function || low.is_empty() {
                return None;
            }
            self.say("sub");
            if function {
                self.say("max");
            } else {
                self.sequence(low)?;
            }
        }
        match high {
            Some(high) => self.power(high),
            None => Some(()),
        }
    }

    fn power(&mut self, high: &[Node]) -> Option<()> {
        match high {
            [Node::Prime] => return None,
            [Node::Letter(name)] if functional(name) => return None,
            [Node::Letter(name)] => self.say(format!("to the {name}-th power")),
            [Node::Minus, Node::Number(number)] if !number.contains('.') => {
                self.say(format!("to the negative {number} power"));
            }
            _ => {
                if let Some(number) = integer(high) {
                    self.say(match number {
                        0 => "to the 0 power".to_owned(),
                        2 => "squared".to_owned(),
                        3 => "cubed".to_owned(),
                        1 | 4..=10 => format!("to the {} power", PARTS[number as usize]),
                        _ => format!("to the {} power", nth(number)),
                    });
                    return Some(());
                }
                if high.is_empty() {
                    return None;
                }
                if high
                    .iter()
                    .any(|node| matches!(node, Node::Letter(name) if functional(name)))
                {
                    return None;
                }
                let inner = high.iter().filter_map(|node| match node {
                    Node::Script { high, .. } => high.as_deref(),
                    _ => None,
                });
                let squares = inner.clone().all(|high| integer(high) == Some(2));
                // A power within is an exponent of its own only in a sum, unless it is a square.
                let sum = high
                    .iter()
                    .any(|node| matches!(node, Node::Plus | Node::Minus));
                let nested = inner.count() > 0 && sum;
                if !nested && !squares {
                    return None;
                }
                let plain = high.iter().all(|node| {
                    atom(node)
                        || matches!(
                            node,
                            Node::Plus | Node::Minus | Node::Script { low: None, .. }
                        )
                        || *node == Node::Sign("divided by")
                });
                if !plain {
                    return None;
                }
                self.say(if nested {
                    "raised to the exponent"
                } else {
                    "raised to the"
                });
                self.sequence(high)?;
                self.say(if nested { "end exponent" } else { "power" });
            }
        }
        Some(())
    }

    fn function(
        &mut self,
        name: &str,
        low: Option<&[Node]>,
        high: Option<&[Node]>,
        after: &[Node],
    ) -> Option<usize> {
        // What it is taken of: one thing, or a bracket.
        let first = after.first()?;
        if let Some(low) = low {
            if high.is_some() || single(low).is_none() {
                return None;
            }
            match name {
                "log" => {
                    self.say("the log base");
                    self.sequence(low)?;
                    self.say("of");
                }
                "max" | "min" => {
                    self.say(format!("{name} over"));
                    self.sequence(low)?;
                    self.say("of");
                }
                _ => return None,
            }
            return (atom(first) || matches!(first, Node::Script { .. })).then_some(0);
        }
        if let Some(high) = high {
            self.say(name);
            self.power(high)?;
            return atom(first).then_some(0);
        }
        if matches!(first, Node::Open('(')) {
            let close = matching(after)?;
            let inner = &after[1..close];
            if after[close] != Node::Close(')') || matches!(name, "determinant") {
                return None;
            }
            if matches!(name, "max" | "min") {
                self.say(format!("{name} of"));
                self.bracketed('(', inner, &after[close])?;
            } else if matches!(
                (name, inner),
                (_, [Node::Number(_) | Node::Letter(_)])
                    | ("log", [Node::Letter(_), Node::Letter(_)])
                    | (
                        "sine" | "cosine" | "tangent",
                        [Node::Number(_), Node::Letter(_)]
                    )
            ) {
                self.say(name);
                self.sequence(inner)?;
            } else if matches!(name, "sine" | "cosine" | "tangent") {
                self.say(format!("the {name} of"));
                self.bracketed('(', inner, &after[close])?;
            } else {
                return None;
            }
            return Some(close + 1);
        }
        if !atom(first) && !matches!(first, Node::Script { .. }) {
            return None;
        }
        // Of several things written together the engine says it otherwise.
        if after.get(1).is_some_and(atom) {
            return None;
        }
        self.say(name);
        Some(0)
    }

    fn big(&mut self, name: &str, low: Option<&[Node]>, high: Option<&[Node]>) -> Option<()> {
        match (name, low, high) {
            ("lim", Some(low), None) => {
                self.say("lim over");
                self.sequence(low)?;
                self.say("of");
            }
            ("sum" | "product" | "integral", Some(low), Some(high)) => {
                self.say(format!("the {name} from"));
                self.sequence(low)?;
                self.say("to");
                self.sequence(high)?;
                self.say("of");
            }
            ("sum" | "product", Some(low), None) => {
                single(low)?;
                self.say(format!("the {name} over"));
                self.sequence(low)?;
                self.say("of");
            }
            _ => return None,
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn a_formula_is_said_in_the_engines_words_or_not_at_all() {
        let text = include_str!("../../tests/upstream/expected/read_aloud_words.json");
        let recorded: Value = serde_json::from_str(text).unwrap();
        let mut wrong = Vec::new();
        let mut left = 0;
        for case in recorded["formulas"].as_array().unwrap() {
            let tex = case[0].as_str().unwrap();
            let theirs = case[1].as_str();
            let must = case[2] == true;
            match words(tex) {
                // The engine puts two spaces where it has nothing to say between.
                Some(ours)
                    if theirs.map(|words| words.split_whitespace().collect::<Vec<_>>())
                        == Some(ours.split_whitespace().collect()) => {}
                None if !must => left += 1,
                ours => wrong.push(format!("{tex}\n  ours   {ours:?}\n  theirs {theirs:?}")),
            }
        }
        assert!(
            wrong.is_empty(),
            "{} wrong, {left} left:\n{}",
            wrong.len(),
            wrong[..wrong.len().min(60)].join("\n")
        );
    }
}
