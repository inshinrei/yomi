fn as_ref<T: core::convert::AsRef<str>>(_: &T) {}

fn borrow<T: core::borrow::Borrow<str>>(_: &T) {}

fn deref<T: core::ops::Deref<Target = str>>(_: &T) {}

pub fn probe() {
    let cap = yomi_id::CodecCap::new();
    let id = cap.remote_i64::<()>(1);
    as_ref(&id);
    borrow(&id);
    deref(&id);
}
