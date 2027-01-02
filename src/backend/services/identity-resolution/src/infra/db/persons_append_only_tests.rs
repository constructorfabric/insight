use std::path::{Path, PathBuf};

const VERBS_THAT_CHANGE_ROWS: &[&str] = &["update", "delete", "truncate", "replace"];
const VERB_WINDOW_TOKENS: usize = 4;
const ORM_WRITES: &[&str] = &[
    "persons::entity::update",
    "persons::entity::delete",
    "persons::activemodel",
];

fn tokens(text: &str) -> Vec<&str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|token| !token.is_empty())
        .collect()
}

fn statement_after(text: &str, from: usize) -> &str {
    let rest = &text[from..];
    let end = rest.find([';', '"']).unwrap_or(rest.len());
    &rest[..end]
}

fn rewrites_persons(source: &str) -> Option<String> {
    let text = source.to_lowercase();

    if let Some(orm) = ORM_WRITES.iter().find(|orm| text.contains(*orm)) {
        return Some(format!("ORM write `{orm}`"));
    }

    let words = tokens(&text);
    for (at, word) in words.iter().enumerate() {
        if *word != "persons" {
            continue;
        }
        let window = &words[at.saturating_sub(VERB_WINDOW_TOKENS)..at];
        if let Some(verb) = window.iter().find(|w| VERBS_THAT_CHANGE_ROWS.contains(w)) {
            return Some(format!("`{verb}` before `persons`: {}", window.join(" ")));
        }
    }

    let mut from = 0;
    while let Some(found) = text[from..].find("into persons") {
        let start = from + found;
        let statement = tokens(statement_after(&text, start)).join(" ");
        if statement.contains("on duplicate key update") {
            return Some("`INSERT INTO persons ... ON DUPLICATE KEY UPDATE`".to_owned());
        }
        from = start + "into persons".len();
    }
    None
}

fn sources(dir: &Path, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            sources(&path, found)?;
        } else if path
            .extension()
            .is_some_and(|ext| ext == "rs" || ext == "sql")
        {
            found.push(path);
        }
    }
    Ok(())
}

#[test]
fn the_detector_flags_every_statement_that_changes_a_persons_row() {
    for (source, flagged) in [
        ("UPDATE persons SET value_id = NULL", true),
        ("update `identity`.`persons` set reason = ''", true),
        ("DELETE FROM persons WHERE id = 1", true),
        ("DELETE p FROM persons p WHERE p.id = 1", true),
        ("TRUNCATE TABLE persons", true),
        ("REPLACE INTO persons (id) VALUES (1)", true),
        (
            "INSERT INTO persons (id) VALUES (1) ON DUPLICATE KEY UPDATE reason = 'x'",
            true,
        ),
        ("persons::Entity::delete_many()", true),
        ("persons::ActiveModel { ..Default::default() }", true),
        ("INSERT IGNORE INTO persons (id) VALUES (1)", false),
        ("SELECT * FROM persons WHERE id = 1", false),
        ("DELETE FROM org_chart WHERE insight_tenant_id = ?", false),
        ("UPDATE persons_log SET x = 1", false),
        (
            "INSERT INTO org_chart_watermark (a) VALUES (1) ON DUPLICATE KEY UPDATE a = 1",
            false,
        ),
        ("persons::Entity::find()", false),
    ] {
        assert_eq!(
            rewrites_persons(source).is_some(),
            flagged,
            "detector verdict for: {source:?}"
        );
    }
}

// INVARIANT: the org_chart skip in `seed_repo` holds only while `persons` is append-only.
#[test]
fn no_code_or_migration_of_the_crate_updates_or_deletes_persons_rows() -> std::io::Result<()> {
    let this_file = Path::new(file!()).file_name();
    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    )?;

    let mut violations = Vec::new();
    for path in files.iter().filter(|p| p.file_name() != this_file) {
        if let Some(why) = rewrites_persons(&std::fs::read_to_string(path)?) {
            violations.push(format!("{}: {why}", path.display()));
        }
    }

    assert!(
        files.len() > 50,
        "the scan must reach the crate sources, found {}",
        files.len()
    );
    assert_eq!(
        violations,
        Vec::<String>::new(),
        "persons is append-only; the org_chart skip misses an in-place change"
    );
    Ok(())
}
