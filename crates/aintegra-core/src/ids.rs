use ulid::Ulid;

/// Prefixed, time-sortable id, e.g. `exe_01j9…`.
pub fn new_id(prefix: &str) -> String {
    format!("{}_{}", prefix, Ulid::generate().to_string().to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ids_are_prefixed_and_unique() {
        let a = new_id("exe");
        let b = new_id("exe");
        assert!(a.starts_with("exe_"));
        assert_ne!(a, b);
    }
}
