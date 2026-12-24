use rustnet::microsoft::asp_net_core::builder::*;

fn main() -> rustnet::system::Result<()> {
    let builder = WebApplication::create_builder_with_args(std::env::args().skip(1));
    let app = builder.build()?;

    app.map_get("/", || "Hello World!");

    app.run()
}
