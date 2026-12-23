//! Reading the documentation's own commands, for the tests that hold a page to
//! the program it describes.
//!
//! In this crate because both binaries' tests need it, and each has to check
//! its own command line: the edit that breaks a documented command is made in
//! the binary's crate, whose tests are the ones that run.

use std::path::{Path, PathBuf};

/// Every command in the pages that runs `program`, as its argument list
/// (`program` first), and the page it is on. Commands are what stands in a
/// fenced shell block, with the environment assignments, the pipe and the
/// comment around them left out.
pub fn documented_commands(root: &Path, program: &str) -> Vec<(PathBuf, Vec<String>)> {
  let mut pages = vec![root.join("README.md")];
  markdown_under(&root.join("docs"), &mut pages);
  let mut out = Vec::new();
  for page in pages {
    let text = std::fs::read_to_string(&page).unwrap_or_default();
    for block in shell_blocks(&text) {
      for line in block.replace("\\\n", " ").lines() {
        let words = words(line);
        let run = words.split(|w| w == "|").find_map(|command| {
          let at = command.iter().position(|w| !is_assignment(w))?;
          (command[at] == program).then(|| command[at..].to_vec())
        });
        if let Some(mut command) = run {
          if let Some(end) = command.iter().position(|w| w == ">" || w == "&&") {
            command.truncate(end);
          }
          out.push((page.clone(), command));
        }
      }
    }
  }
  out
}

fn markdown_under(dir: &Path, out: &mut Vec<PathBuf>) {
  for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
    let path = entry.path();
    if path.is_dir() {
      markdown_under(&path, out);
    } else if path.extension().is_some_and(|e| e == "md") {
      out.push(path);
    }
  }
}

fn shell_blocks(text: &str) -> Vec<String> {
  let mut out = Vec::new();
  let mut open: Option<String> = None;
  for line in text.lines() {
    let trimmed = line.trim();
    match &mut open {
      None if matches!(trimmed, "```bash" | "```sh") => open = Some(String::new()),
      None => {}
      Some(_) if trimmed == "```" => out.extend(open.take()),
      Some(block) => {
        block.push_str(trimmed);
        block.push('\n');
      }
    }
  }
  out
}

/// `NAME=value`, which a shell takes as environment for what follows.
fn is_assignment(word: &str) -> bool {
  word.split_once('=').is_some_and(|(name, _)| {
    !name.is_empty() && name.chars().all(|c| c == '_' || c.is_ascii_uppercase())
  })
}

/// A line split the way a shell would, as far as the pages need it: quotes
/// group, and `#` at the start of a word begins a comment. A placeholder such
/// as `<acme-id>` is one word.
fn words(line: &str) -> Vec<String> {
  let mut out: Vec<String> = Vec::new();
  let (mut word, mut quote, mut any) = (String::new(), None, false);
  for c in line.chars() {
    match (quote, c) {
      (Some(q), c) if c == q => quote = None,
      (Some(_), c) => word.push(c),
      (None, '\'' | '"') => {
        quote = Some(c);
        any = true;
      }
      (None, '#') if word.is_empty() && !any => break,
      (None, c) if c.is_whitespace() => {
        if any || !word.is_empty() {
          out.push(std::mem::take(&mut word));
        }
        any = false;
      }
      (None, c) => word.push(c),
    }
  }
  if any || !word.is_empty() {
    out.push(word);
  }
  out
}

#[cfg(test)]
#[path = "docs_reading_tests.rs"]
mod tests;
