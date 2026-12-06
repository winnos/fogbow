use rust_sample::Greeting;

fn main() {
    let name = std::env::args().nth(1);
    println!("{}", greeting_for(name.as_deref()));
}

fn greeting_for(name: Option<&str>) -> String {
    Greeting::new(name.unwrap_or_default()).render()
}

#[cfg(test)]
mod tests {
    use super::greeting_for;

    #[test]
    fn greets_the_given_name() {
        assert_eq!(greeting_for(Some("Tempest")), "Hello, Tempest!");
    }

    #[test]
    fn greets_rust_by_default() {
        assert_eq!(greeting_for(None), "Hello, Rust!");
    }
}
