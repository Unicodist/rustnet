mod worker;

use rustnet::microsoft::extensions::hosting::*;
use rustnet::prelude::*;

fn main() -> rustnet::system::Result<()> {
    let mut builder = Host::create_application_builder_with_args(std::env::args().skip(1));
    builder.services.add_hosted_service::<worker::Worker>();

    let host = builder.build()?;
    host.run()
}
