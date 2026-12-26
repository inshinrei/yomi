fn assert_serialize<T: serde::Serialize>(value: &T) {
    let _ = value;
}

pub fn probe() {
    let cap = yomi_id::CodecCap::new();
    let id = cap.remote_i64::<()>(1);
    assert_serialize(&id);
}
