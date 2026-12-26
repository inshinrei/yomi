fn from_i64<T: core::convert::From<i64>>(value: i64) -> T {
    T::from(value)
}

fn try_from_str<T: core::convert::TryFrom<&'static str>>(
    value: &'static str,
) -> Result<T, T::Error> {
    T::try_from(value)
}

fn parse_str<T: core::str::FromStr>(value: &str) -> Result<T, T::Err> {
    T::from_str(value)
}

pub fn probe() {
    let _from: yomi_id::RemoteId<()> = from_i64(1);
    let _try: Result<yomi_id::RemoteId<()>, _> = try_from_str("1");
    let _parsed: Result<yomi_id::RemoteId<()>, _> = parse_str("1");
}
