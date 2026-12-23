fn main() {
    let names = vec![String::from("Ash"), String::from("rustnet")];
    let total = hello::total_length(&names);
    println!("total = {total}");
    for arg in std::env::args().skip(1) {
        println!("arg {arg}");
    }
}
