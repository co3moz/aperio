//! How a page's commands are read: a reader that skipped them quietly would
//! leave every page unchecked and every test green.

use super::*;

#[test]
fn a_line_is_split_the_way_a_shell_would() {
  assert_eq!(
    words(r#"api maintenance on '*.example.com' --reason "a # b"  # why"#),
    [
      "api",
      "maintenance",
      "on",
      "*.example.com",
      "--reason",
      "a # b"
    ]
  );
  assert_eq!(
    words("grant <acme-id>:admin \"\""),
    ["grant", "<acme-id>:admin", ""]
  );
  assert!(is_assignment("APERIO_SERVER_TOKEN=x=y"));
  assert!(!is_assignment("--set=x") && !is_assignment("url=http"));
}

#[test]
fn commands_are_found_past_their_environment_pipes_and_continuations() {
  let root = std::env::temp_dir().join(format!("aperio-docs-{}", std::process::id()));
  std::fs::create_dir_all(root.join("docs/deep")).unwrap();
  let page = "text `prog not this`\n```bash\nprintf x | prog login --password -\nA=1 B=2 prog run \\\n  --flag v > out.csv\nother prog\n```\n```yaml\nprog: no\n```\n";
  std::fs::write(root.join("docs/deep/page.md"), page).unwrap();
  let found: Vec<Vec<String>> = documented_commands(&root, "prog")
    .into_iter()
    .map(|(_, command)| command)
    .collect();
  std::fs::remove_dir_all(&root).unwrap();
  assert_eq!(
    found,
    [
      vec!["prog", "login", "--password", "-"],
      vec!["prog", "run", "--flag", "v"]
    ]
  );
}
