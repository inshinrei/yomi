struct A;
struct B;

fn same_brand<T: PartialEq<U>, U>(left: &T, right: &U) -> bool {
    left == right
}

pub fn probe() -> bool {
    let cap = yomi_id::CodecCap::new();
    same_brand(&cap.remote_i64::<A>(1), &cap.remote_i64::<B>(1))
}
