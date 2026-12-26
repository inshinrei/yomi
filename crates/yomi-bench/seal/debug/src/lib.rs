pub fn probe() {
    let cap = yomi_id::CodecCap::new();
    let id = cap.remote_i64::<()>(1);
    let _shown = format!("{:?}", id);
}
