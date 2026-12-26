struct A;
struct B;

fn same_brand<T: PartialEq<U>, U>(left: &T, right: &U) -> bool {
    left == right
}

pub fn probe() -> bool {
    same_brand(
        &yomi_id::LocalId::<A>::from_raw(1),
        &yomi_id::LocalId::<B>::from_raw(1),
    )
}
