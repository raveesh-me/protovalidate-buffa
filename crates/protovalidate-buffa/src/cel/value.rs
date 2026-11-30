//! A runtime-typed CEL value, for the few places a transpiled expression
//! can't know an element's type statically: mixed-type list literals
//! (`[1, 'a']`) and `unique()`.

/// A CEL scalar whose type is only known at run time.
#[derive(Debug, Clone)]
pub enum Value {
    /// `null`.
    Null,
    /// `bool`.
    Bool(bool),
    /// `int`.
    Int(i64),
    /// `uint`.
    UInt(u64),
    /// `double`.
    Double(f64),
    /// `string`.
    String(String),
    /// `bytes`.
    Bytes(Vec<u8>),
}

/// CEL equality: values of different types are unequal, except numbers,
/// which compare by numeric value across `int`, `uint` and `double`. A NaN
/// equals nothing, itself included; `-0.0 == 0.0`.
impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::String(a), Self::String(b)) => a == b,
            (Self::Bytes(a), Self::Bytes(b)) => a == b,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::UInt(a), Self::UInt(b)) => a == b,
            (Self::Double(a), Self::Double(b)) => a == b,
            (Self::Int(i), Self::UInt(u)) | (Self::UInt(u), Self::Int(i)) => {
                u64::try_from(*i).is_ok_and(|i| i == *u)
            }
            (Self::Int(i), Self::Double(d)) | (Self::Double(d), Self::Int(i)) => {
                int_eq_double(i128::from(*i), *d)
            }
            (Self::UInt(u), Self::Double(d)) | (Self::Double(d), Self::UInt(u)) => {
                int_eq_double(i128::from(*u), *d)
            }
            _ => false,
        }
    }
}

/// Whether an integer equals a double exactly (no rounding either way).
fn int_eq_double(i: i128, d: f64) -> bool {
    // An f64 with no fraction and a magnitude under 2^127 is an integer that
    // `as i128` converts exactly, so comparing as integers is exact.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the fraction and range are checked first, so the conversion is exact"
    )]
    {
        d.fract() == 0.0 && d.abs() < 1.7e38 && (d as i128) == i
    }
}

macro_rules! from_scalar {
    ($($t:ty => $variant:ident as $wide:ty),* $(,)?) => {$(
        impl From<$t> for Value {
            fn from(v: $t) -> Self {
                Self::$variant(<$wide>::from(v))
            }
        }
    )*};
}

from_scalar! {
    bool => Bool as bool,
    i32 => Int as i64,
    i64 => Int as i64,
    u32 => UInt as u64,
    u64 => UInt as u64,
    f32 => Double as f64,
    f64 => Double as f64,
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Self::String(v.to_owned())
    }
}

impl From<String> for Value {
    fn from(v: String) -> Self {
        Self::String(v)
    }
}

impl From<&[u8]> for Value {
    fn from(v: &[u8]) -> Self {
        Self::Bytes(v.to_vec())
    }
}

/// CEL's `unique()`: whether no two items are equal under CEL equality
/// (so NaNs never collide, and `-0.0` collides with `0.0`).
pub fn unique<I>(items: I) -> bool
where
    I: IntoIterator<Item = Value>,
{
    let items: Vec<Value> = items.into_iter().collect();
    items
        .iter()
        .enumerate()
        .all(|(i, a)| items[i + 1..].iter().all(|b| a != b))
}

#[cfg(test)]
mod tests {
    use super::{Value, unique};

    #[test]
    fn numbers_compare_across_types_exactly() {
        assert_eq!(Value::Int(1), Value::UInt(1));
        assert_eq!(Value::Int(1), Value::Double(1.0));
        assert_eq!(Value::UInt(u64::MAX), Value::UInt(u64::MAX));
        assert_ne!(Value::Int(-1), Value::UInt(u64::MAX));
        assert_ne!(
            Value::Int(i64::MAX),
            Value::Double(9.223_372_036_854_776e18)
        );
        assert_ne!(Value::Int(1), Value::Double(1.5));
        assert_ne!(Value::Int(1), Value::String("1".into()));
        assert_ne!(Value::Double(f64::NAN), Value::Double(f64::NAN));
        assert_eq!(Value::Double(-0.0), Value::Double(0.0));
    }

    #[test]
    fn unique_follows_cel_equality() {
        assert!(unique([1i64, 2, 3].map(Value::from)));
        assert!(!unique([1i64, 2, 1].map(Value::from)));
        assert!(unique([f64::NAN, f64::NAN].map(Value::from)));
        assert!(!unique([0.0f64, -0.0].map(Value::from)));
        assert!(!unique([
            Value::Int(1),
            Value::from("a"),
            Value::Double(1.0)
        ]));
        assert!(unique([Value::Int(1), Value::from("1")]));
        assert!(unique(Vec::<Value>::new()));
    }
}
