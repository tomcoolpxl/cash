//! Where the commands inside a `$(...)`, a `<(...)` or a `${ ...; }` end.
//!
//! The `)` of a case pattern has no `(`, and a `}` is a word like any other but where a
//! command begins, so counting them is not enough. [`CommandScan`] follows the tokens of
//! the commands as far as that needs: whether a command begins at the next word, which is
//! where Bash knows its reserved words, and which `case`, `(` and `{` are open. It judges
//! no syntax: of commands Bash refuses it says some end, and their parse says what is wrong.

/// What a word means where it comes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// A command begins: the reserved words are known.
    Command,
    /// After a command's first word: every word is an argument.
    Argument,
    /// After `time`, whose options come before the command.
    Time,
    /// After `for`, `select` or `function`: a name.
    Name,
    /// After `coproc`: a name, or the command.
    Coproc,
    /// After such a name: `do` and `{` are reserved words there.
    AfterName,
    /// After `case`: its subject.
    Subject,
    /// After the subject: `in`.
    In,
    /// Where a clause's pattern, or the `esac`, begins.
    ClauseStart,
    /// In a clause's pattern, up to its `)`.
    Pattern,
}

/// What the words between two parentheses are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Commands.
    Commands,
    /// The words of `[[ ... ]]`.
    DoubleBrackets,
    /// The elements of `a=( ... )`, or a group inside `[[ ... ]]`.
    Words,
}

/// A pair of parentheses, or all the commands.
#[derive(Clone, Debug)]
struct Level {
    mode: Mode,
    place: Place,
    /// How many `case`s are open.
    cases: usize,
    /// How many `{`s are open.
    groups: usize,
}

impl Level {
    const fn new(mode: Mode) -> Self {
        Self {
            mode,
            place: Place::Command,
            cases: 0,
            groups: 0,
        }
    }
}

/// The token before, for what a `(` after it opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Before {
    /// `<` or `>`: a process substitution.
    Redirection,
    /// `name=`: a compound assignment.
    Assignment,
    /// Anything else.
    Other,
}

/// The scan of the commands in one construct.
#[derive(Clone, Debug)]
pub(crate) struct CommandScan {
    /// The character that ends the construct: `)` or `}`.
    closing: char,
    /// The parentheses open inside it, itself first: never empty.
    levels: Vec<Level>,
    before: Before,
    /// How many levels there were at the `((` that began an arithmetic command.
    arithmetic_command: Option<usize>,
}

impl CommandScan {
    /// The scan of commands that a `closing` ends, from their start.
    pub(crate) fn new(closing: char) -> Self {
        Self {
            closing,
            levels: vec![Level::new(Mode::Commands)],
            before: Before::Other,
            arithmetic_command: None,
        }
    }

    /// The scan of what follows `$((`, whose second `(` was read already.
    pub(crate) fn after_two_parentheses() -> Self {
        let mut scan = Self::new(')');
        scan.levels.push(Level::new(Mode::Commands));
        scan
    }

    pub(crate) const fn closing(&self) -> char {
        self.closing
    }

    /// Whether the words are those of a `[[ ... ]]`.
    pub(crate) fn in_double_brackets(&self) -> bool {
        self.levels
            .last()
            .is_some_and(|level| level.mode == Mode::DoubleBrackets)
    }

    /// Whether `c`, where a token would begin, ends the construct.
    pub(crate) fn ends_at(&self, c: char) -> bool {
        let [level] = self.levels.as_slice() else {
            return false;
        };
        c == self.closing
            && if c == ')' {
                level.place != Place::Pattern
            } else {
                level.mode == Mode::Commands && level.place == Place::Command && level.groups == 0
            }
    }

    /// Notes that the `(` read now is the first of a `((`, an arithmetic command's.
    pub(crate) fn begins_arithmetic_command(&mut self) {
        self.arithmetic_command.get_or_insert(self.levels.len());
    }

    /// Follows the operator `operator`; whether it ended an arithmetic command.
    pub(crate) fn operator(&mut self, operator: &str) -> bool {
        let before = std::mem::replace(&mut self.before, Before::Other);
        match operator {
            "(" => self.open(before),
            ")" => return self.close(),
            _ => {
                if operator.contains(['<', '>']) {
                    self.before = Before::Redirection;
                }
                if let Some(level) = self.levels.last_mut()
                    && level.mode == Mode::Commands
                {
                    level.follow_operator(operator);
                }
            }
        }
        false
    }

    /// Follows a `(`.
    fn open(&mut self, before: Before) {
        let Some(level) = self.levels.last_mut() else {
            return;
        };
        if level.place == Place::ClauseStart {
            // The `(` before a pattern, whose `)` is the pattern's as without it.
            level.place = Place::Pattern;
            return;
        }
        let inner = match (before, level.mode) {
            // A process substitution is a word, or a part of one.
            (Before::Redirection, mode) => {
                if mode == Mode::Commands {
                    level.place = Place::Argument;
                }
                Mode::Commands
            }
            (Before::Assignment, Mode::Commands) => {
                level.place = Place::Argument;
                Mode::Words
            }
            // A subshell, or a function's `()`: a reserved word may come after it.
            (Before::Other, Mode::Commands) => {
                level.place = Place::Command;
                Mode::Commands
            }
            (_, Mode::DoubleBrackets | Mode::Words) => Mode::Words,
        };
        self.levels.push(Level::new(inner));
    }

    /// Follows a `)` that does not end the construct; whether it ended an arithmetic
    /// command.
    fn close(&mut self) -> bool {
        if let Some(level) = self.levels.last_mut()
            && level.place == Place::Pattern
        {
            level.place = Place::Command;
            return false;
        }
        if self.levels.len() > 1 {
            self.levels.pop();
        }
        self.arithmetic_command
            .take_if(|levels| *levels == self.levels.len())
            .is_some()
    }

    /// Follows the word `word`; blanks alone are none.
    pub(crate) fn word(&mut self, word: &str) {
        let word = word.trim_matches([' ', '\t']);
        if word.is_empty() {
            return;
        }
        self.before = if word.ends_with('=') && crate::tokenizer::is_assignment_word(word) {
            Before::Assignment
        } else {
            Before::Other
        };
        let Some(level) = self.levels.last_mut() else {
            return;
        };
        match level.mode {
            Mode::Commands => level.follow_word(word),
            Mode::DoubleBrackets if word == "]]" => {
                level.mode = Mode::Commands;
                level.place = Place::Command;
            }
            Mode::DoubleBrackets | Mode::Words => {}
        }
    }
}

impl Level {
    /// Follows an operator that is no parenthesis.
    fn follow_operator(&mut self, operator: &str) {
        self.place = match operator {
            // Newlines come anywhere between a `case`'s words, and `|` between patterns.
            "\n" | "|" if matches!(self.place, Place::In | Place::ClauseStart | Place::Pattern) => {
                self.place
            }
            ";;" | ";&" | ";;&" if self.cases > 0 => Place::ClauseStart,
            // After a redirection no word is a reserved one: `>file if` runs `if`.
            _ if operator.contains(['<', '>']) => Place::Argument,
            _ => Place::Command,
        };
    }

    /// Follows a word.
    fn follow_word(&mut self, word: &str) {
        self.place = match self.place {
            Place::Command => self.command_word(word),
            Place::Time if word.starts_with('-') => Place::Time,
            Place::Time => self.command_word(word),
            Place::Coproc => match self.command_word(word) {
                Place::Argument if self.mode == Mode::Commands => Place::AfterName,
                place => place,
            },
            Place::Name => Place::AfterName,
            Place::AfterName if matches!(word, "do" | "{") => self.command_word(word),
            Place::AfterName | Place::Argument => Place::Argument,
            Place::Subject => Place::In,
            Place::In if word == "in" => Place::ClauseStart,
            Place::In => Place::Argument,
            Place::ClauseStart if word == "esac" => self.command_word(word),
            Place::ClauseStart | Place::Pattern => Place::Pattern,
        };
    }

    /// Follows a word where a command begins, and says what the next one is.
    fn command_word(&mut self, word: &str) -> Place {
        match word {
            "if" | "then" | "elif" | "else" | "fi" | "while" | "until" | "do" | "done" | "!" => {
                Place::Command
            }
            "{" => {
                self.groups += 1;
                Place::Command
            }
            "}" => {
                self.groups = self.groups.saturating_sub(1);
                Place::Command
            }
            "case" => {
                self.cases += 1;
                Place::Subject
            }
            "esac" => {
                self.cases = self.cases.saturating_sub(1);
                Place::Command
            }
            "for" | "select" | "function" => Place::Name,
            "coproc" => Place::Coproc,
            "time" => Place::Time,
            "[[" => {
                self.mode = Mode::DoubleBrackets;
                Place::Argument
            }
            _ => Place::Argument,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ParserOptions;
    use crate::tokenizer::{TokenizerOptions, commands_end, tokenize_str};
    use crate::word::WordPiece;

    /// Commands with a `)` or a `}` that ends no construct, each as they stand between the
    /// opening and the closing.
    const PARENTHESES: &[&str] = &[
        "",
        "case x in x) echo in;; esac",
        "case x in (x) echo in;; esac",
        "case x in in|esac) echo in;; esac",
        "case x in a) ;; esac; case y in y) ;; esac",
        "case x in x) case y in y) echo;& z) echo;;& *) echo;; esac;; esac",
        "case x in x) (case y in y) echo;; esac);; esac",
        "case x\nin\n# a comment )\nx) echo;;\nesac",
        "echo case x in",
        "echo esac; echo case",
        "for case in a b; do echo $case; done",
        "for x do case $x in x) echo;; esac; done",
        "for ((i=0;i<2;i++)); do case $i in 0) echo;; esac; done",
        "while case x in x) false;; esac do :; done",
        "! case x in x) false;; esac",
        "time -p case x in x) echo;; esac",
        "f() { case $1 in (a|b) echo;; *) echo;; esac; }; f a",
        "a=(case esac \")\"); echo $a",
        "[[ x == case || ( a == a ) ]] && echo",
        "cat <(case x in x) echo;; esac) case",
        "cat a<(case x in x) echo;; esac) case",
        // After a blank, as `$((` begins arithmetic.
        " ((x=1<<2)); cat <<E\nin )\nE\n",
        " (( (1) + (2<<3) )); cat <<E\nin )\nE\n",
        "cat <<E; (echo a)\nx )\nE\n",
        "cat <<E; case x in x) echo;; esac\nesac )\nE\n",
        "cat <<E; cat <<'F'\nx )\nE\ny `' )\nF\n",
        "echo $(echo \")\") ${x#)} `echo ')'` \\) ')' $')'",
        "echo a # it's )\n",
    ];
    const BRACES: &[&str] = &[
        "echo a; ",
        "echo a\n",
        "echo a}b; ",
        "echo } ; ",
        "echo {a,b}; ",
        "{ echo a; } ",
        "f() { echo in; }; f; ",
        "function f { echo in; }; f; ",
        "coproc N { echo in; }; ",
        "(echo b)",
        "if true; then { echo a; } fi ",
        "case x in x) echo in;; esac ",
        "case \"}\" in \"}\") echo in;; esac; ",
        "a=(1 } 2); ",
        "cat <<E\na ) b }\nE\n",
        "echo a # it's }\n",
        "echo ${x#\\}} \\} \"}\"; ",
    ];

    /// The text of the substitution that is all of `word`.
    fn substitution(word: &str) -> Option<String> {
        let pieces = crate::word::parse(word, &ParserOptions::default()).ok()?;
        match pieces.as_slice() {
            [piece] => match &piece.piece {
                WordPiece::CommandSubstitution(command)
                | WordPiece::ProcessSubstitution { command, .. }
                | WordPiece::CurrentShellCommandSubstitution { command, .. } => {
                    Some(command.clone())
                }
                _ => None,
            },
            _ => None,
        }
    }

    #[test]
    fn the_tokenizer_and_the_word_parser_find_the_same_end() {
        let options = TokenizerOptions::default();
        for (closing, opening, texts) in [(')', "$(", PARENTHESES), ('}', "${ ", BRACES)] {
            for text in texts {
                let after = format!("{text}{closing}{closing} x");
                assert_eq!(
                    commands_end(&after, closing, &options),
                    Some(text.len()),
                    "{after:?}"
                );
                // The word parser reads the text as written, in a here-document's body.
                let word = format!("{opening}{text}{closing}");
                assert_eq!(substitution(&word).as_deref(), Some(*text), "{word:?}");
                // And the tokenizer's word, which has no comment any more.
                let tokens = tokenize_str(&word).unwrap();
                let [token] = tokens.as_slice() else {
                    panic!("{word:?} is one word, not {tokens:?}");
                };
                assert!(substitution(token.to_str()).is_some(), "{word:?}");
            }
        }
    }

    #[test]
    fn commands_that_nothing_ends_have_no_end() {
        let options = TokenizerOptions::default();
        for (text, closing) in [
            ("echo a", ')'),
            ("case x in x) echo", ')'),
            ("echo 'a)", ')'),
            ("echo a }", '}'),
            ("{ echo a; ", '}'),
        ] {
            assert_eq!(commands_end(text, closing, &options), None, "{text:?}");
        }
    }

    #[test]
    fn a_subscript_ends_at_its_own_bracket() {
        for input in ["a[b[1] + 1]=x", "$[ a[b[1]] ]", "m[\"]\" x]=1"] {
            let tokens = tokenize_str(input).unwrap();
            let words: Vec<_> = tokens.iter().map(crate::Token::to_str).collect();
            assert_eq!(words, [input]);
        }
    }
}
