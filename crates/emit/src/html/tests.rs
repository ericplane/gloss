//! Tests of the built-in site.

use super::*;

#[test]
fn moonwave_markers_hide_parts_of_the_readme() {
    let readme = "# Badges\n<!--moonwave-hide-before-this-line-->\n# Lib\nText.\n<!--moonwave-hide-after-this-line-->\nGitHub only.\n";
    assert_eq!(moonwave_hide(readme).as_deref(), Some("# Lib\nText.\n"));
    assert_eq!(moonwave_hide("Badge\n<!--moonwave-hide-before-this-line-->\nText\n").as_deref(), Some("Text\n"));
    assert_eq!(moonwave_hide("Text\n  <!--moonwave-hide-after-this-line-->\nLinks\n").as_deref(), Some("Text\n"));
    assert_eq!(moonwave_hide("# Lib\n"), None);
}

#[test]
fn routes_and_urls() {
    assert_eq!(url_path("https://me.github.io/lib"), "/lib/");
    assert_eq!(url_path("https://me.github.io/lib/"), "/lib/");
    assert_eq!(url_path("https://example.org"), "/");
    assert_eq!(page_file(""), "index.html");
    assert_eq!(page_file("guide/install"), "guide/install/index.html");
    assert_eq!(route_url(""), "./");
    assert_eq!(route_url("api/lantern"), "api/lantern/");
    assert_eq!(capitalize("lantern"), "Lantern");
}

#[test]
fn search_summaries_are_plain_text() {
    let summary = "The **advanced** [escape hatch](x.md) for `Get` &amp; [Server.Set]. More text.";
    assert_eq!(plain_sentence(summary), "The advanced escape hatch for Get & Server.Set.");
}
