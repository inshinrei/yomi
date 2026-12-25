#[cfg(test)]
mod tests {
    fn present() -> Option<i32> {
        Some(1)
    }

    #[test]
    fn unwrap_and_expect_are_allowed() {
        let value = present().unwrap();
        let also = present().expect("present");
        assert_eq!(value, also);
    }

    #[test]
    #[should_panic(expected = "probe")]
    fn panic_is_allowed() {
        panic!("probe");
    }
}
