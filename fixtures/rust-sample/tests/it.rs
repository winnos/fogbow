use rust_sample::Greeting;

#[test]
fn trims_and_repeats_the_greeting() {
    assert_eq!(
        Greeting::new(" Tempest ").repeat(2),
        ["Hello, Tempest!", "Hello, Tempest!"]
    );
}
