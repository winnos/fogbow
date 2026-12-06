use rust_sample::Greeting;

fn main() {
    for line in Greeting::new("Tempest").repeat(2) {
        println!("{line}");
    }
}
