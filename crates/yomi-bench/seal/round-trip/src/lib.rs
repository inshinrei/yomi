pub fn probe() {
    let cap = yomi_id::CodecCap::new();
    let id = cap.remote_i64::<()>(i64::MAX);
    assert_eq!(cap.i64(&id), Some(i64::MAX));
}
