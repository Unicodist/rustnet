//! What the lambdas of queries accept, and the types they return.

use rustnet_entity_framework_core::query::ExpressionNode;
use rustnet_entity_framework_core::*;
use rustnet_system::{DateOnly, DateTime, Guid};

#[derive(Entity)]
struct Blog {
    blog_id: i32,
    parent_id: Option<i32>,
    url: String,
    title: Option<String>,
    price: f64,
    views: i64,
    is_active: bool,
    created: DateTime,
    published: Option<DateOnly>,
    code: Guid,
    data: Vec<u8>,
}

type Condition = Expression<Blog, bool>;

// References are operands too.
#[allow(clippy::needless_borrows_for_generic_args)]
#[test]
fn operands_convert_like_in_csharp() {
    let b = Blog::properties();
    let url = String::from("a");
    let urls = vec![String::from("a")];
    let none: Option<i32> = None;
    let conditions: Vec<Condition> = vec![
        b.blog_id.eq(1),
        b.blog_id.eq(&1),
        b.blog_id.eq(none),
        b.blog_id.eq(b.parent_id),
        b.blog_id.eq(b.blog_id),
        b.parent_id.eq(1),
        b.parent_id.eq(None),
        b.parent_id.eq(Some(1)),
        b.parent_id.eq(b.blog_id),
        b.parent_id.ge(b.parent_id),
        b.parent_id.gt(3),
        b.views.lt(10),
        b.price.le(1.5),
        b.url.eq("a"),
        b.url.eq(&url),
        b.url.eq(url.clone()),
        b.url.ne(b.title),
        b.title.eq("a"),
        b.title.eq(&url),
        b.title.eq(None),
        b.title.contains("a"),
        b.title.starts_with(&url),
        b.url.ends_with(b.url),
        b.url.like("%a"),
        b.title.is_null_or_empty(),
        b.title.length().gt(3),
        b.url.to_lower().trim().eq("a"),
        b.data.eq(&[1u8, 2][..]),
        b.data.eq(vec![1]),
        b.blog_id.is_in([1, 2]),
        b.blog_id.is_in(&vec![1]),
        b.parent_id.is_in([1, 2]),
        b.parent_id.is_in([Some(1), None]),
        b.blog_id.is_in([b.blog_id, b.blog_id]),
        b.url.is_in(["a", "b"]),
        b.url.is_in(&urls),
        b.title.is_in(urls),
        b.code.eq(Guid::default()),
        b.created.year().eq(2026),
        b.published.month().eq(b.parent_id),
        b.created.hour().ge(8),
        b.is_active.and(true),
        !b.is_active,
        b.is_active & b.blog_id.gt(1) | !b.url.eq("x"),
        b.is_active.eq(b.blog_id.gt(1)),
        (b.price * 2.0 + b.blog_id.cast::<f64>()).gt(3.0),
        (b.blog_id % 2).eq(0),
        (b.parent_id + b.blog_id - 1).eq(-b.blog_id),
        (b.url + "/" + b.title.get_value_or_default("")).eq("x"),
        b.parent_id.get_value_or_default(b.blog_id).eq(1),
        b.parent_id.has_value(),
        b.blog_id.to_nullable().has_value(),
        Expression::constant(true),
    ];
    assert_eq!(conditions.len(), 53);
    let _: Expression<Blog, Option<i32>> = b.title.length();
    let _: Expression<Blog, i32> = b.url.length();
    let _: Expression<Blog, Option<f64>> = b.parent_id.cast::<f64>();
}

#[test]
fn lists_can_contain_expressions() {
    let b = Blog::properties();
    let node = b.blog_id.is_in([Expression::constant(1), b.blog_id + 1]).into_node();
    let ExpressionNode::Binary(query::BinaryOperator::OrElse, list, _) = node else { panic!("{node:?}") };
    assert!(matches!(&*list, ExpressionNode::In(_, values) if values[..] == [DbValue::Int32(1)]));
}

#[test]
fn long_expressions_can_be_dropped_and_shared() {
    let b = Blog::properties();
    let mut condition: Condition = Expression::constant(false);
    let mut middle = None;
    let mut text = b.url + "";
    let mut trimmed = b.url.trim();
    for n in 0..200_000 {
        condition = condition.or(b.blog_id.eq(n));
        text = (text + "a").trim();
        trimmed = trimmed.trim();
        if n == 100_000 {
            middle = Some(condition.clone());
        }
    }
    drop((condition, text, trimmed));
    // What is shared is still complete.
    let node = middle.unwrap().into_node();
    let mut nodes = vec![&node];
    let mut count = 0;
    while let Some(node) = nodes.pop() {
        count += 1;
        nodes.extend(node.operands());
    }
    assert_eq!(count, 1 + 4 * 100_001);
}
