pub fn probe() {
    // `loop {}` has any type, so a public field would compile.
    let _id = yomi_id::RemoteId::<()> {
        raw: loop {},
        _marker: core::marker::PhantomData,
    };
}
