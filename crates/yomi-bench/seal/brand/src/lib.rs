struct A;
struct B;

pub fn probe() -> bool {
    yomi_id::LocalId::<A>::from_raw(1) == yomi_id::LocalId::<B>::from_raw(1)
}
