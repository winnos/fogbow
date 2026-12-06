//! Build a greeting for a named audience.

const DEFAULT_NAME: &str = "Rust";

/// A greeting that borrows the audience's name.
///
/// ```
/// use rust_sample::Greeting;
/// assert_eq!(Greeting::new("world").render(), "Hello, world!");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Greeting<'a> {
    name: &'a str,
}

impl<'a> Greeting<'a> {
    pub fn new(name: &'a str) -> Self {
        let name = name.trim();
        let name = if name.is_empty() { DEFAULT_NAME } else { name };
        Self { name }
    }

    pub fn render(&self) -> String {
        format!("Hello, {}!", self.name)
    }

    pub fn repeat(&self, count: usize) -> Vec<String> {
        (0..count).map(|_| self.render()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Greeting;

    #[test]
    fn blank_name_uses_the_default() {
        assert_eq!(Greeting::new("  ").render(), "Hello, Rust!");
    }
}
