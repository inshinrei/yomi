use crate::{Answer, Cap, Delivery, Fail, Fault, NetFault, ReqId, Sim, TabId};
use core::mem::{align_of, size_of};

const _: () = assert!(size_of::<ReqId>() == 8 && align_of::<ReqId>() == 8);
const _: () = assert!(size_of::<TabId>() == 1 && align_of::<TabId>() == 1);
const _: () = assert!(size_of::<Cap>() == 1 && align_of::<Cap>() == 1);
const _: () = assert!(size_of::<Fail>() == 16 && align_of::<Fail>() == 8);
const _: () = assert!(size_of::<Fault>() == 24 && align_of::<Fault>() == 8);
const _: () = assert!(size_of::<NetFault>() == 16 && align_of::<NetFault>() == 8);
const _: () = assert!(size_of::<Answer>() == 16 && align_of::<Answer>() == 8);
const _: () = assert!(size_of::<Delivery>() == 24 && align_of::<Delivery>() == 8);

#[cfg(not(target_arch = "wasm32"))]
const _: () = assert!(size_of::<Sim>() == 144 && align_of::<Sim>() == 8);

#[cfg(target_arch = "wasm32")]
const _: () = assert!(size_of::<Sim>() == 96 && align_of::<Sim>() == 8);
