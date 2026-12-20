//! README.md and .env.example must name every setting the server reads (config::OPTIONS).

use rusttogether::config::OPTIONS;

fn read(name: &str) -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/").to_string() + name).unwrap()
}

#[test]
fn readme_lists_every_option_with_its_flag() {
    let readme = read("README.md");
    for o in OPTIONS {
        assert!(readme.contains(&format!("`{}`", o.var)), "README.md: {} fehlt", o.var);
        assert!(readme.contains(&format!("`--{}`", o.flag)), "README.md: --{} fehlt", o.flag);
    }
}

#[test]
fn env_example_lists_every_visible_option() {
    let example = read(".env.example");
    for o in OPTIONS.iter().filter(|o| !o.hidden) {
        assert!(example.contains(&format!("{}=", o.var)), ".env.example: {} fehlt", o.var);
    }
}
