//! crate docs
/// item docs
pub fn f(x: u32) -> u32 {
    /* block
       comment */
    x + 1 // add
}

#[cfg(test)]
mod t {
    #[test]
    fn works() { assert_eq!(super::f(1), 2); }
}
