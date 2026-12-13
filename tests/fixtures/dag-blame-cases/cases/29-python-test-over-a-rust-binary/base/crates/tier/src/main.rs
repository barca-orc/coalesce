mod limits;

fn main() {
    let value: u32 = std::env::args().nth(1).unwrap().parse().unwrap();
    println!("{}", if value >= limits::GOLD { "gold" } else { "basic" });
}
