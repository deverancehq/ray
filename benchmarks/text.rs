use std::fmt::Write;

fn main() {
    let mut text = String::new();
    for i in 0..std::hint::black_box(40_000) {
        write!(text, "{}", i % 10).unwrap();
    }
    println!("{}", text.len());
}
