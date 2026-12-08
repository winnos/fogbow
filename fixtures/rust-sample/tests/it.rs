use rust_sample::Greeting;

#[test]
fn trims_and_repeats_the_greeting() {
    assert_eq!(
        Greeting::new(" Fogbow ").repeat(2),
        ["Hello, Fogbow!", "Hello, Fogbow!"]
    );
}
