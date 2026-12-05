use std::ops::Range;

use sqlparser::ast::Statement;
use sqlparser::dialect::ClickHouseDialect;
use sqlparser::keywords::Keyword;
use sqlparser::parser::Parser;
use sqlparser::tokenizer::{Token, Tokenizer, Whitespace};

/// Parses `sql` as ClickHouse runs it, past the forms sqlparser rejects.
///
/// # Errors
///
/// Returns the parser's rejection of `sql`.
//
// WORKAROUND: sqlparser rejects three ClickHouse forms: the `FINAL` table
// modifier after a table alias, tuple element access (`dimensions.1`), and the
// expression alias `WITH <expr> AS name`. A parse failure is retried with the
// first two blanked out and each expression alias read as `name AS (SELECT
// <expr>)`, which keeps every relation the expression reads. Only the retry
// input is altered: the SQL that reaches ClickHouse is the caller's.
//
// SAFETY: the retry parses the edited token vector itself. Printing tokens
// back to SQL drops the escapes inside string literals, and the parser then
// sees a statement other than the one ClickHouse runs.
pub fn parse_read_statements(sql: &str) -> Result<Vec<Statement>, String> {
    let rejection = match Parser::parse_sql(&ClickHouseDialect {}, sql) {
        Ok(statements) => return Ok(statements),
        Err(e) => format!("query must be a single SELECT statement: {e}"),
    };

    let Some(rewritten) = rewrite_unparsed_forms(sql) else {
        return Err(rejection);
    };
    Parser::new(&ClickHouseDialect {})
        .with_tokens(rewritten)
        .parse_statements()
        .map_err(|_| rejection)
}

fn rewrite_unparsed_forms(sql: &str) -> Option<Vec<Token>> {
    let tokens = Tokenizer::new(&ClickHouseDialect {}, sql).tokenize().ok()?;

    let (stripped, stripped_any) = strip_modifiers(tokens);
    let (rewritten, aliased_any) = expression_aliases_as_ctes(&stripped);

    (stripped_any || aliased_any).then_some(rewritten)
}

fn strip_modifiers(tokens: Vec<Token>) -> (Vec<Token>, bool) {
    let mut kept = Vec::with_capacity(tokens.len());
    let mut found = false;
    let mut previous: Option<Token> = None;
    for token in tokens {
        if matches!(token, Token::Whitespace(_)) {
            kept.push(token);
            continue;
        }
        let final_modifier =
            is_keyword(&token, Keyword::FINAL) && previous.as_ref().is_some_and(ends_table_factor);
        let tuple_index = is_tuple_index(&token) && previous.as_ref().is_some_and(ends_expression);
        if final_modifier || tuple_index {
            found = true;
            previous = Some(token);
            continue;
        }
        previous = Some(token.clone());
        kept.push(token);
    }
    (kept, found)
}

fn expression_aliases_as_ctes(tokens: &[Token]) -> (Vec<Token>, bool) {
    let mut out = Vec::with_capacity(tokens.len());
    let mut changed = false;
    let mut at = 0;
    while at < tokens.len() {
        let token = &tokens[at];
        out.push(token.clone());
        at += 1;
        if !is_keyword(token, Keyword::WITH) {
            continue;
        }
        let Some((items, body)) = with_items(tokens, at) else {
            continue;
        };

        for (index, item) in items.into_iter().enumerate() {
            if index > 0 {
                out.push(Token::Comma);
            }
            let item = &tokens[item];
            let Some((expression, alias)) = expression_alias(item) else {
                let (inner, inner_changed) = expression_aliases_as_ctes(item);
                changed |= inner_changed;
                out.extend(inner);
                continue;
            };
            let (inner, _) = expression_aliases_as_ctes(expression);
            changed = true;
            out.extend([
                Token::Whitespace(Whitespace::Space),
                alias.clone(),
                Token::Whitespace(Whitespace::Space),
                Token::make_keyword("AS"),
                Token::Whitespace(Whitespace::Space),
                Token::LParen,
                Token::make_keyword("SELECT"),
                Token::Whitespace(Whitespace::Space),
            ]);
            out.extend(inner);
            out.extend([Token::RParen, Token::Whitespace(Whitespace::Space)]);
        }
        at = body;
    }
    (out, changed)
}

/// The comma-separated items of the WITH clause that starts at `from`, and
/// the index of the SELECT that follows them.
fn with_items(tokens: &[Token], from: usize) -> Option<(Vec<Range<usize>>, usize)> {
    let mut items = Vec::new();
    let mut depth = 0_usize;
    let mut item_start = from;
    for (at, token) in tokens.iter().enumerate().skip(from) {
        match token {
            Token::LParen | Token::LBracket => depth += 1,
            Token::RParen | Token::RBracket => depth = depth.saturating_sub(1),
            Token::Comma if depth == 0 => {
                items.push(item_start..at);
                item_start = at + 1;
            }
            _ if depth == 0 && is_keyword(token, Keyword::SELECT) => {
                items.push(item_start..at);
                return Some((items, at));
            }
            _ => {}
        }
    }
    None
}

/// `<expr> AS name` as `(expr, name)`; `None` for a `name AS (query)` CTE.
fn expression_alias(item: &[Token]) -> Option<(&[Token], &Token)> {
    let significant: Vec<usize> = item
        .iter()
        .enumerate()
        .filter(|(_, token)| !matches!(token, Token::Whitespace(_)))
        .map(|(at, _)| at)
        .collect();
    let [first, second, third, ..] = significant[..] else {
        return None;
    };
    let is_cte = matches!(item[first], Token::Word(_))
        && is_keyword(&item[second], Keyword::AS)
        && item[third] == Token::LParen;
    if is_cte {
        return None;
    }

    let [.., as_at, alias_at] = significant[..] else {
        return None;
    };
    (is_keyword(&item[as_at], Keyword::AS) && matches!(item[alias_at], Token::Word(_)))
        .then(|| (&item[..as_at], &item[alias_at]))
}

fn is_keyword(token: &Token, keyword: Keyword) -> bool {
    matches!(token, Token::Word(word) if word.keyword == keyword && word.quote_style.is_none())
}

fn is_tuple_index(token: &Token) -> bool {
    matches!(token, Token::Number(digits, _)
        if digits.len() > 1
            && digits.starts_with('.')
            && digits[1..].bytes().all(|byte| byte.is_ascii_digit()))
}

fn ends_expression(token: &Token) -> bool {
    matches!(
        token,
        Token::Word(_) | Token::RParen | Token::RBracket | Token::Number(..)
    )
}

fn ends_table_factor(token: &Token) -> bool {
    match token {
        Token::Word(word) => word.quote_style.is_some() || word.keyword == Keyword::NoKeyword,
        Token::RParen => true,
        _ => false,
    }
}
