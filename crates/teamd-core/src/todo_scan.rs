//! Read-only Markdown checkbox progress scanner for linked project repositories.
//!
//! Inspired by `dgate`'s `task_progress.rs`, this module inspects up to 32 Markdown files
//! (64 KiB read cap per file) across `TODO.md`, `.sdd/specs/*/tasks.md`, and `.todo-flow/**/*.md`
//! without ever modifying the filesystem.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const MAX_FILES: usize = 32;
const MAX_FILE_BYTES: u64 = 64 * 1024;
const MAX_OPEN_ITEMS: usize = 12;
const MAX_OPEN_ITEM_CHARS: usize = 120;
const TODO_FLOW_MAX_DEPTH: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoSourceSummary {
    pub path: String,
    pub done: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoTodoSummary {
    pub done: usize,
    pub total: usize,
    pub pct: i64,
    pub sources: Vec<TodoSourceSummary>,
    pub open_items: Vec<String>,
}

/// Scan a repository directory strictly read-only for Markdown task checkboxes.
///
/// Returns `None` if `repo_root` does not exist or is not a directory.
pub fn scan_repo_todos(repo_root: &Path) -> Option<RepoTodoSummary> {
    if repo_root.as_os_str().is_empty() || !repo_root.is_dir() {
        return None;
    }

    let mut targets: Vec<(String, PathBuf)> = Vec::new();

    // 1) <repo_root>/TODO.md
    let root_todo = repo_root.join("TODO.md");
    if root_todo.is_file() {
        targets.push(("TODO.md".to_string(), root_todo));
    }

    // 2) <repo_root>/.sdd/specs/*/tasks.md
    if targets.len() < MAX_FILES {
        let specs_dir = repo_root.join(".sdd").join("specs");
        if specs_dir.is_dir() {
            let mut spec_entries = read_sorted_entries(&specs_dir);
            for (name, path, is_dir, _is_file) in spec_entries.drain(..) {
                if targets.len() >= MAX_FILES {
                    break;
                }
                if !is_dir || name.starts_with('.') {
                    continue;
                }
                let tasks_md = path.join("tasks.md");
                if tasks_md.is_file() {
                    targets.push((format!(".sdd/specs/{name}/tasks.md"), tasks_md));
                }
            }
        }
    }

    // 3) <repo_root>/.todo-flow/**/*.md (max depth 3, skip hidden non-target dirs)
    if targets.len() < MAX_FILES {
        let todo_flow_dir = repo_root.join(".todo-flow");
        if todo_flow_dir.is_dir() {
            collect_todo_flow_md(&todo_flow_dir, ".todo-flow", 1, &mut targets);
        }
    }

    let mut total_done = 0usize;
    let mut total_all = 0usize;
    let mut sources: Vec<TodoSourceSummary> = Vec::new();
    let mut open_items: Vec<String> = Vec::new();

    for (rel_path, full_path) in targets.into_iter().take(MAX_FILES) {
        let Some(content) = read_file_capped(&full_path, MAX_FILE_BYTES) else {
            continue;
        };
        let (done, total) = parse_checkboxes(&content, &mut open_items);
        if total > 0 {
            total_done += done;
            total_all += total;
            sources.push(TodoSourceSummary {
                path: rel_path,
                done,
                total,
            });
        }
    }

    let pct = if total_all == 0 {
        0
    } else {
        ((total_done as f64 / total_all as f64) * 100.0).round() as i64
    };

    Some(RepoTodoSummary {
        done: total_done,
        total: total_all,
        pct,
        sources,
        open_items,
    })
}

fn cap_str_bytes(input: &str, max_bytes: u64) -> &str {
    let max = max_bytes as usize;
    if input.len() <= max {
        return input;
    }
    let mut end = max;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

/// Parse Markdown checkbox progress from an in-memory document.
///
/// The input is capped at the same byte limit used for repository file scans,
/// fenced code blocks are ignored, and open-item count/length caps are enforced.
pub fn parse_markdown_todo_summary(source_path: &str, markdown: &str) -> RepoTodoSummary {
    let capped = cap_str_bytes(markdown, MAX_FILE_BYTES);
    let mut open_items: Vec<String> = Vec::new();
    let (done, total) = parse_checkboxes(capped, &mut open_items);
    let pct = if total == 0 {
        0
    } else {
        ((done as f64 / total as f64) * 100.0).round() as i64
    };
    let sources = if total > 0 {
        vec![TodoSourceSummary {
            path: source_path.to_string(),
            done,
            total,
        }]
    } else {
        Vec::new()
    };

    RepoTodoSummary {
        done,
        total,
        pct,
        sources,
        open_items,
    }
}

/// Return sorted `(file_name, full_path, is_dir, is_file)` entries without following symlinks.
fn read_sorted_entries(dir: &Path) -> Vec<(String, PathBuf, bool, bool)> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        entries.push((name, entry.path(), ft.is_dir(), ft.is_file()));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

fn collect_todo_flow_md(
    dir: &Path,
    rel_prefix: &str,
    depth: usize,
    targets: &mut Vec<(String, PathBuf)>,
) {
    if depth > TODO_FLOW_MAX_DEPTH || targets.len() >= MAX_FILES {
        return;
    }

    for (name, path, is_dir, is_file) in read_sorted_entries(dir) {
        if targets.len() >= MAX_FILES {
            break;
        }
        if name.starts_with('.') {
            continue;
        }
        let rel = format!("{rel_prefix}/{name}");
        if is_file {
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("md"))
            {
                targets.push((rel, path));
            }
        } else if is_dir && depth < TODO_FLOW_MAX_DEPTH {
            collect_todo_flow_md(&path, &rel, depth + 1, targets);
        }
    }
}

fn read_file_capped(path: &Path, max_bytes: u64) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(max_bytes).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn detect_opening_fence(trimmed: &str) -> Option<(char, usize)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let len = trimmed.bytes().take_while(|&b| b == first as u8).count();
    if len < 3 {
        return None;
    }
    let rest = &trimmed[len..];
    // Per CommonMark, backtick fence info strings cannot contain backticks
    // (prevents inline triple-backtick spans from opening a fenced block).
    if first == '`' && rest.contains('`') {
        return None;
    }
    Some((first, len))
}

fn is_closing_fence(trimmed: &str, fence_char: char, min_len: usize) -> bool {
    let len = trimmed
        .bytes()
        .take_while(|&b| b == fence_char as u8)
        .count();
    if len < min_len {
        return false;
    }
    trimmed[len..].trim().is_empty()
}

fn parse_checkboxes(content: &str, open_items: &mut Vec<String>) -> (usize, usize) {
    let mut done = 0usize;
    let mut total = 0usize;
    let mut in_fence: Option<(char, usize)> = None;

    for raw_line in content.lines() {
        let trimmed = raw_line.trim_start();

        if let Some((fence_char, fence_len)) = in_fence {
            if is_closing_fence(trimmed, fence_char, fence_len) {
                in_fence = None;
            }
            continue;
        }

        if let Some(fence) = detect_opening_fence(trimmed) {
            in_fence = Some(fence);
            continue;
        }

        let after_bullet = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("-\t"))
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("*\t"));

        let Some(after_bullet) = after_bullet else {
            continue;
        };
        let rest = after_bullet.trim_start();

        if let Some(item_rest) = rest
            .strip_prefix("[x]")
            .or_else(|| rest.strip_prefix("[X]"))
        {
            if item_rest.is_empty() || item_rest.starts_with(char::is_whitespace) {
                done += 1;
                total += 1;
            }
        } else if let Some(item_rest) = rest.strip_prefix("[ ]") {
            if item_rest.is_empty() || item_rest.starts_with(char::is_whitespace) {
                total += 1;
                if open_items.len() < MAX_OPEN_ITEMS {
                    let text = item_rest.trim();
                    if !text.is_empty() {
                        let clipped: String = text
                            .chars()
                            .take(MAX_OPEN_ITEM_CHARS)
                            .collect::<String>()
                            .trim_end()
                            .to_string();
                        if !clipped.is_empty() {
                            open_items.push(clipped);
                        }
                    }
                }
            }
        }
    }

    (done, total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::new_id;

    struct TempRepo {
        root: PathBuf,
    }

    impl TempRepo {
        fn new(label: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "teamd_todo_scan_{label}_{}_{}",
                std::process::id(),
                new_id("")
            ));
            fs::create_dir_all(&root).unwrap();
            Self { root }
        }

        fn write(&self, rel: &str, content: &str) {
            let full = self.root.join(rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(full, content).unwrap();
        }
    }

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn test_missing_or_file_path_returns_none() {
        let missing = std::env::temp_dir().join(format!("nonexistent_repo_{}", new_id("")));
        assert!(scan_repo_todos(&missing).is_none());

        let repo = TempRepo::new("file_not_dir");
        repo.write("single.md", "- [ ] task\n");
        assert!(scan_repo_todos(&repo.root.join("single.md")).is_none());

        // Empty existing directory returns Some with 0/0/0%
        let empty = scan_repo_todos(&repo.root).expect("existing dir returns Some");
        assert_eq!(empty.done, 0);
        assert_eq!(empty.total, 0);
        assert_eq!(empty.pct, 0);
        assert!(empty.sources.is_empty());
        assert!(empty.open_items.is_empty());
    }

    #[test]
    fn test_ignores_checkboxes_inside_fenced_code_blocks() {
        let repo = TempRepo::new("fences");
        repo.write(
            "TODO.md",
            r#"# Tasks
- [x] Real done dash lower
- [X] Real done dash upper
* [x] Real done star
- [ ] Real open dash
* [ ] Real open star

```markdown
- [ ] Fake open inside backtick fence
- [x] Fake done inside backtick fence
```

~~~text
* [ ] Fake open inside tilde fence
* [X] Fake done inside tilde fence
~~~

    - [ ] Nested real open item

Inline ```not a fence``` should not swallow below:
- [x] After inline code
"#,
        );

        let summary = scan_repo_todos(&repo.root).expect("summary");
        assert_eq!(summary.done, 4);
        assert_eq!(summary.total, 7);
        assert_eq!(summary.pct, 57); // 4/7 = 57.14 -> 57
        assert_eq!(summary.sources.len(), 1);
        assert_eq!(summary.sources[0].path, "TODO.md");
        assert_eq!(
            summary.open_items,
            vec![
                "Real open dash".to_string(),
                "Real open star".to_string(),
                "Nested real open item".to_string(),
            ]
        );
    }

    #[test]
    fn test_discovers_root_sdd_and_todo_flow_respecting_depth_and_hidden() {
        let repo = TempRepo::new("discovery");
        repo.write("TODO.md", "- [x] Root done\n- [ ] Root open\n");
        repo.write(
            ".sdd/specs/auth/tasks.md",
            "- [x] SDD auth 1\n- [X] SDD auth 2\n",
        );
        repo.write(
            ".sdd/specs/billing/tasks.md",
            "* [ ] SDD billing open\n",
        );
        // Depth 1, 2, 3 under .todo-flow should be discovered
        repo.write(".todo-flow/top.md", "- [x] Flow depth 1\n");
        repo.write(".todo-flow/tracks/t1.md", "- [ ] Flow depth 2\n");
        repo.write(".todo-flow/tracks/sub/t2.md", "- [x] Flow depth 3\n");
        // Depth 4 should be ignored
        repo.write(
            ".todo-flow/tracks/sub/deep/t3.md",
            "- [ ] Flow depth 4 should be skipped\n",
        );
        // Hidden subdir inside .todo-flow should be ignored
        repo.write(
            ".todo-flow/.hidden/secret.md",
            "- [ ] Hidden dir should be skipped\n",
        );
        // Non-markdown files ignored
        repo.write(".todo-flow/notes.txt", "- [ ] Not markdown\n");
        // Markdown with no checkboxes should not pollute sources
        repo.write(".todo-flow/README.md", "# Just docs\nNo boxes here.\n");

        let summary = scan_repo_todos(&repo.root).expect("summary");
        assert_eq!(summary.done, 5);
        assert_eq!(summary.total, 8);
        assert_eq!(summary.pct, 63); // 5/8 = 62.5 -> 63
        let paths: Vec<&str> = summary.sources.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "TODO.md",
                ".sdd/specs/auth/tasks.md",
                ".sdd/specs/billing/tasks.md",
                ".todo-flow/top.md",
                ".todo-flow/tracks/sub/t2.md",
                ".todo-flow/tracks/t1.md",
            ]
        );
        assert_eq!(
            summary.open_items,
            vec![
                "Root open".to_string(),
                "SDD billing open".to_string(),
                "Flow depth 2".to_string(),
            ]
        );
    }

    #[test]
    fn test_caps_open_items_chars_file_count_and_file_bytes() {
        let repo = TempRepo::new("caps");

        // 15 open items with a very long Korean line (>120 chars)
        let mut md = String::new();
        let long_korean = "가".repeat(150);
        md.push_str(&format!("- [ ] {long_korean}\n"));
        for i in 2..=15 {
            md.push_str(&format!("- [ ] Open item #{i}\n"));
        }
        repo.write("TODO.md", &md);

        let summary = scan_repo_todos(&repo.root).expect("summary");
        assert_eq!(summary.total, 15);
        assert_eq!(summary.done, 0);
        assert_eq!(summary.open_items.len(), 12);
        assert_eq!(summary.open_items[0].chars().count(), 120);

        // 64 KiB read cap test
        let repo_big = TempRepo::new("big_file");
        let mut big = String::from("- [x] Before cap\n");
        big.push_str(&"x".repeat(70 * 1024));
        big.push_str("\n- [ ] After 64KiB cap\n");
        repo_big.write("TODO.md", &big);
        let big_summary = scan_repo_todos(&repo_big.root).expect("big summary");
        assert_eq!(big_summary.done, 1);
        assert_eq!(big_summary.total, 1);

        // 32 file cap test
        let repo_many = TempRepo::new("many_files");
        for i in 0..40 {
            repo_many.write(
                &format!(".todo-flow/file_{i:02}.md"),
                "- [x] One task\n",
            );
        }
        let many_summary = scan_repo_todos(&repo_many.root).expect("many summary");
        assert_eq!(many_summary.sources.len(), 32);
        assert_eq!(many_summary.done, 32);
        assert_eq!(many_summary.total, 32);
    }

    #[test]
    fn test_parse_markdown_todo_summary_fences_and_caps() {
        let long_korean = "가".repeat(150);
        let mut markdown = String::from("# Tasks\n- [x] Real done\n");
        markdown.push_str(&format!("- [ ] {long_korean}\n"));
        for i in 2..=15 {
            markdown.push_str(&format!("- [ ] Open item #{i}\n"));
        }
        markdown.push_str(
            "```markdown\n- [ ] Fenced open\n- [x] Fenced done\n```\n~~~text\n- [ ] Tilde fenced\n~~~\n",
        );

        let summary = parse_markdown_todo_summary("github:TODO.md", &markdown);
        assert_eq!(summary.done, 1);
        assert_eq!(summary.total, 16);
        assert_eq!(summary.pct, 6);
        assert_eq!(summary.sources.len(), 1);
        assert_eq!(summary.sources[0].path, "github:TODO.md");
        assert_eq!(summary.sources[0].done, 1);
        assert_eq!(summary.sources[0].total, 16);
        assert_eq!(summary.open_items.len(), MAX_OPEN_ITEMS);
        assert_eq!(summary.open_items[0].chars().count(), MAX_OPEN_ITEM_CHARS);
        assert!(!summary.open_items.iter().any(|item| item.contains("Fenced")));

        let no_boxes = parse_markdown_todo_summary("github:EMPTY.md", "# No checkboxes\n");
        assert_eq!(no_boxes.done, 0);
        assert_eq!(no_boxes.total, 0);
        assert!(no_boxes.sources.is_empty());
        assert!(no_boxes.open_items.is_empty());

        let mut big = String::from("- [x] Before cap\n");
        big.push_str(&"x".repeat(70 * 1024));
        big.push_str("\n- [ ] After 64KiB cap\n");
        let capped = parse_markdown_todo_summary("github:BIG.md", &big);
        assert_eq!(capped.done, 1);
        assert_eq!(capped.total, 1);
    }
}
