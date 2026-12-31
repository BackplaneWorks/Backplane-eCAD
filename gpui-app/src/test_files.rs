//! Files that the tests with real boards and sheets get from `scripts/test-real.py`.

/// The files that a variable names, with `:` between them, or `;` on Windows, where a path has a colon of its own.
pub fn listed(name: &str) -> Vec<String> {
    let all = std::env::var_os(name).unwrap_or_else(|| panic!("{name} is not set"));
    std::env::split_paths(&all).map(|p| p.into_os_string().into_string().unwrap()).collect()
}
