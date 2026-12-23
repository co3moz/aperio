//! What a link from the dashboard means, and that any other means nothing.

use super::*;

fn read(link: &str) -> Result<Server, Refused> {
  sign_in_link(&tauri::Url::parse(link).unwrap())
}

/// The one a test of the dashboard writes (desktopLink.test.ts).
#[test]
fn the_dashboards_link_signs_in() {
  let server =
    read("aperio://connect?server=https%3A%2F%2Faperio.example.com%3A8443&token=apr_a%2Bb%26c%3Dd")
      .unwrap();
  assert_eq!(server.url, "https://aperio.example.com:8443");
  assert_eq!(server.token, "apr_a+b&c=d");
  assert_eq!(server.proxy, None);
}

#[test]
fn a_browser_may_write_it_its_own_way() {
  for link in [
    "aperio://connect/?server=a.example.com&token=t",
    "aperio:connect?token=t&server=https://a.example.com/aperio/",
  ] {
    assert_eq!(read(link).unwrap().url, "https://a.example.com", "{link}");
  }
}

#[test]
fn anything_else_is_no_sign_in() {
  for link in [
    "aperio://connect",
    "aperio://connect?server=a.example.com",
    "aperio://connect?server=a.example.com&token=%20",
    "aperio://connect?server=ftp://a.example.com&token=t",
    "aperio://share?server=a.example.com&token=t",
    "https://connect?server=a.example.com&token=t",
  ] {
    assert_eq!(read(link), Err(refused("link_unusable")), "{link}");
  }
}
