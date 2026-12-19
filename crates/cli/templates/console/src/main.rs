use rustnet::prelude::*;

fn main() {
    // See https://github.com/Unicodist/rustnet for more information.
    let words = list!["Hello", "World!"];
    println!("{}", string::join(", ", &words));
}
