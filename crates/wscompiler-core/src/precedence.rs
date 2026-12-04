//! Expression precedence values used by decompilation and source writing.

pub const fn assign() -> i32 {
    10
}
pub const fn or() -> i32 {
    20
}
pub const fn and() -> i32 {
    30
}
pub const fn bit_or() -> i32 {
    43
}
pub const fn bit_xor() -> i32 {
    44
}
pub const fn bit_and() -> i32 {
    45
}
pub const fn equality() -> i32 {
    50
}
pub const fn relational() -> i32 {
    60
}
pub const fn additive() -> i32 {
    70
}
pub const fn multiplicative() -> i32 {
    80
}
pub const fn unary() -> i32 {
    90
}
pub const fn primary() -> i32 {
    100
}
