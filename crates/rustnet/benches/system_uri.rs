//! `System.Uri`: parsing, the cached properties, resolution and
//! `UriBuilder`, with the `url` crate's WHATWG parser as a reference.
//!
//! Run with `cargo bench -p rustnet --bench system_uri`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet::system::{Uri, UriBuilder, UriComponents, UriFormat};
use std::hint::black_box;

const SIMPLE: &str = "https://example.com/docs/index.html?lang=en#intro";
const MESSY: &str = "HTTP://User@Example.COM:80/a/./b/../c/%7Euser?q=a%20b#top";
const IRI: &str = "http://bücher.example/straße?ä=ö";

fn parse(c: &mut Criterion) {
    let mut g = c.benchmark_group("uri parse");
    for (name, s) in [("simple", SIMPLE), ("messy", MESSY), ("iri", IRI)] {
        g.bench_function(format!("Uri::new {name}"), |b| b.iter(|| Uri::new(black_box(s)).unwrap()));
        g.bench_function(format!("url::Url::parse {name}"), |b| b.iter(|| url::Url::parse(black_box(s)).unwrap()));
    }
    g.bench_function("Uri::new + absolute_uri messy", |b| {
        b.iter(|| Uri::new(black_box(MESSY)).unwrap().absolute_uri().unwrap().len())
    });
    g.bench_function("Uri::new C:\\ path", |b| b.iter(|| Uri::new(black_box("C:\\dir\\sub\\file.txt")).unwrap()));
    g.finish();
}

fn properties(c: &mut Criterion) {
    let mut g = c.benchmark_group("uri properties");
    let uri = Uri::new(MESSY).unwrap();
    g.bench_function("absolute_uri (cached)", |b| b.iter(|| black_box(&uri).absolute_uri().unwrap().len()));
    g.bench_function("host", |b| b.iter(|| black_box(&uri).host().unwrap().len()));
    g.bench_function("get_components HttpRequestUrl", |b| {
        b.iter(|| black_box(&uri).get_components(UriComponents::HTTP_REQUEST_URL, UriFormat::UriEscaped).unwrap())
    });
    g.bench_function("to_string (cached)", |b| b.iter(|| black_box(&uri).to_string()));
    let other = Uri::new("http://user@example.com/a/c/~user?q=a%20b#other").unwrap();
    g.bench_function("== (fresh clones)", |b| {
        b.iter(|| Uri::new(black_box(MESSY)).unwrap() == black_box(&other).clone())
    });
    g.finish();
}

fn resolve(c: &mut Criterion) {
    let mut g = c.benchmark_group("uri resolve");
    let base = Uri::new("http://a/b/c/d;p?q").unwrap();
    g.bench_function("Uri::with_base ../g", |b| b.iter(|| Uri::with_base(&base, black_box("../g")).unwrap()));
    let url_base = url::Url::parse("http://a/b/c/d;p?q").unwrap();
    g.bench_function("url::Url::join ../g", |b| b.iter(|| url_base.join(black_box("../g")).unwrap()));
    let target = Uri::new("http://a/b/x/y?z").unwrap();
    g.bench_function("make_relative_uri", |b| b.iter(|| base.make_relative_uri(black_box(&target)).unwrap()));
    g.bench_function("escape_data_string", |b| b.iter(|| Uri::escape_data_string(black_box("a b/c?d=é&e"))));
    g.bench_function("UriBuilder to uri", |b| {
        b.iter(|| {
            let mut builder = UriBuilder::with_scheme_host_port_path("https", "example.com", 8443, "a b").unwrap();
            builder.set_query("x=1");
            builder.uri().unwrap()
        })
    });
    g.finish();
}

criterion_group!(benches, parse, properties, resolve);
criterion_main!(benches);
