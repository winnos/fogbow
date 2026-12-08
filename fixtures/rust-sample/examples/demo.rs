use rust_sample::Greeting;

fn main() {
    for line in Greeting::new("Fogbow").repeat(2) {
        println!("{line}");
    }
}
