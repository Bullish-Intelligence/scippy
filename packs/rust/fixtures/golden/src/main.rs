mod util;
mod shapes;
use util::helper;
use crate::shapes::Point;
use crate::shapes::Token;

fn main() {
    let n = helper(2);
    let p: Point = make(n);
    let t: Token = Token();
    let _ = Token;
    let k = 1;
    let k = k + 1;
    consume(k);
}

fn make(k: i32) -> Point {
    let k = k;
    Point { x: k }
}

fn consume(k: i32) -> i32 {
    let k = k + 1;
    k
}
