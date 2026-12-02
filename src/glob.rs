//! Glob patterns relative to a repository root: `**` crosses directories, `*` and `?` stay within one segment.

#[derive(Debug, PartialEq)]
enum Token {
    DirectoriesThenSlash, // "**/": any number of directories, possibly none
    Anything,             // "**"
    Star,                 // "*"
    One,                  // "?"
    Literal(char),
}

fn tokens(pattern: &str) -> Vec<Token> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i..].starts_with(&['*', '*', '/']) {
            out.push(Token::DirectoriesThenSlash);
            i += 3;
        } else if chars[i..].starts_with(&['*', '*']) {
            out.push(Token::Anything);
            i += 2;
        } else {
            out.push(match chars[i] {
                '*' => Token::Star,
                '?' => Token::One,
                c => Token::Literal(c),
            });
            i += 1;
        }
    }
    out
}

fn matches(tokens: &[Token], text: &[char]) -> bool {
    let Some((first, rest)) = tokens.split_first() else {
        return text.is_empty();
    };
    match first {
        Token::DirectoriesThenSlash => {
            matches(rest, text)
                || text
                    .iter()
                    .enumerate()
                    .any(|(i, c)| *c == '/' && matches(rest, &text[i + 1..]))
        }
        Token::Anything => (0..=text.len()).any(|i| matches(rest, &text[i..])),
        Token::Star => {
            let reach = text.iter().position(|c| *c == '/').unwrap_or(text.len());
            (0..=reach).any(|i| matches(rest, &text[i..]))
        }
        Token::One => text.first().is_some_and(|c| *c != '/') && matches(rest, &text[1..]),
        Token::Literal(expected) => text.first() == Some(expected) && matches(rest, &text[1..]),
    }
}

/// Whether the whole of `text` (a path with forward slashes) matches the pattern.
#[must_use]
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    matches(&tokens(pattern), &text)
}

#[must_use]
pub fn any_match(patterns: &[String], text: &str) -> bool {
    patterns.iter().any(|p| glob_match(p, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_star_crosses_directories_and_single_star_does_not() {
        assert!(glob_match("src/**/*.py", "src/a/b/c.py"));
        assert!(glob_match("src/**/*.py", "src/c.py"));
        assert!(glob_match("src/**", "src/a/b.py"));
        assert!(glob_match("src/*.py", "src/a.py"));
        assert!(!glob_match("src/*.py", "src/a/b.py"));
        assert!(glob_match("a?.md", "ab.md"));
        assert!(!glob_match("a?.md", "a/b.md"));
    }

    #[test]
    fn dots_are_literal() {
        assert!(!glob_match("a.md", "aXmd"));
        assert!(glob_match("*.md", "README.md"));
    }

    #[test]
    fn a_pattern_must_match_the_whole_path() {
        assert!(!glob_match("src", "src/a.py"));
        assert!(glob_match("**/*Test.kt", "src/test/AppTest.kt"));
    }
}
