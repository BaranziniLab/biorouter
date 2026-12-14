biorouter::keep_this_test_binary_off_the_os_credential_store!();

use minijinja::render;

#[test]
fn sign_in_results_are_readable_without_loading_assets() {
    let pages = [
        include_str!("../src/oauth/oauth_callback.html"),
        include_str!("../src/config/signup_openrouter/templates/error.html"),
        include_str!("../src/config/signup_openrouter/templates/invalid.html"),
        include_str!("../src/config/signup_openrouter/templates/success.html"),
        include_str!("../src/config/signup_tetrate/templates/error.html"),
        include_str!("../src/config/signup_tetrate/templates/invalid.html"),
        include_str!("../src/config/signup_tetrate/templates/success.html"),
    ];
    let sample = "Example <client> & test";
    for template in pages {
        let page = render!(template, name => sample, error => sample);
        assert!(page.contains("name=\"viewport\""));
        assert!(page.contains("prefers-color-scheme: dark"));
        assert!(page.contains("overflow-wrap: anywhere"));
        assert_eq!(page.matches("<h1>").count(), 1);
        for resource in ["<script", "<link", "<img", "url(", "@import"] {
            assert!(!page.contains(resource));
        }
        if template.contains("{{") {
            assert!(page.contains("Example &lt;client&gt; &amp; test"));
            assert!(!page.contains(sample));
        }
    }
}
