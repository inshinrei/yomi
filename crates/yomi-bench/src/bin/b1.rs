fn main() -> std::process::ExitCode {
    let local_bytes = core::mem::size_of::<yomi_id::LocalId<()>>();
    let wide_bytes = core::mem::size_of::<u128>();
    if local_bytes != 8 || wide_bytes != 16 {
        return std::process::ExitCode::from(1);
    }
    let ratio = wide_bytes / local_bytes;
    println!("local_bytes {local_bytes}");
    println!("wide_bytes {wide_bytes}");
    println!("ratio {ratio}");
    println!("choice u64");
    std::process::ExitCode::SUCCESS
}
