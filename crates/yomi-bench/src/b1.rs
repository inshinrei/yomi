use yomi_id::LocalId;

#[test]
fn b1_keeps_the_eight_byte_local_id() {
    let local_bytes = core::mem::size_of::<LocalId<()>>();
    let wide_bytes = core::mem::size_of::<u128>();
    assert_eq!(local_bytes, 8);
    assert_eq!(wide_bytes, 16);
    assert_eq!(
        core::mem::size_of::<[LocalId<()>; 1024]>() * 2,
        core::mem::size_of::<[u128; 1024]>()
    );
}
