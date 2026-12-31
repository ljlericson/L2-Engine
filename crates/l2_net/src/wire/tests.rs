use std::{collections::BTreeMap, fmt::Debug};

use serde::de::DeserializeOwned;

use super::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Shape {
    Nothing,
    Circle(f32),
    Line(i32, i32),
    Text { text: String, bold: bool },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Everything {
    small: (i8, u8, i16, u16),
    large: (i32, u32, i64, u64),
    real: (f32, f64),
    letter: char,
    unit: (),
    shapes: Vec<Shape>,
    names: BTreeMap<String, Option<u32>>,
    array: [u8; 4],
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Nested(Option<Box<Nested>>);

fn assert_same<T: Serialize + DeserializeOwned + PartialEq + Debug>(value: T) -> usize {
    let bytes = to_bytes(&value).unwrap();
    assert_eq!(from_bytes::<T>(&bytes).unwrap(), value);
    // Nothing is missing without an error.
    for length in 0..bytes.len() {
        assert!(from_bytes::<T>(&bytes[..length]).is_err());
    }
    let longer = [&bytes[..], &[0]].concat();
    assert_eq!(from_bytes::<T>(&longer), Err(Error::TooLong));
    bytes.len()
}

fn everything() -> Everything {
    Everything {
        small: (i8::MIN, u8::MAX, i16::MIN, u16::MAX),
        large: (i32::MIN, u32::MAX, i64::MIN, u64::MAX),
        real: (-0.1, 1e300),
        letter: '日',
        unit: (),
        shapes: vec![
            Shape::Nothing,
            Shape::Circle(2.0),
            Shape::Line(-1, 1),
            Shape::Text {
                text: "hällo".into(),
                bold: true,
            },
        ],
        names: [("a".into(), None), ("b".into(), Some(7))].into(),
        array: [1, 2, 3, 4],
    }
}

#[test]
fn everything_stays_the_same() {
    assert_same(everything());
    assert_same(Nested(Some(Box::new(Nested(None)))));
}

#[test]
fn small_numbers_take_few_bytes() {
    assert_eq!(assert_same(100_u64), 1);
    assert_eq!(assert_same(-60_i64), 1);
    assert_eq!(assert_same(300_u32), 2);
    assert_eq!(assert_same(-8000_i32), 2);
    assert_eq!(assert_same(Shape::Nothing), 1);
}

#[test]
fn nonsense_is_an_error_and_not_a_crash() {
    // A list that claims to be huge.
    let mut writer = Writer::default();
    writer.number(u64::MAX);
    let huge = writer.into_bytes();
    assert!(from_bytes::<Vec<u8>>(&huge).is_err());
    assert!(from_bytes::<Vec<()>>(&huge).is_err());
    assert!(from_bytes::<String>(&huge).is_err());
    assert!(from_bytes::<Nested>(&[1; 100_000]).is_err());
    assert_eq!(from_bytes::<bool>(&[2]), Err(Error::Invalid));
    assert_eq!(from_bytes::<u16>(&[255, 255, 127]), Err(Error::Invalid));
    assert_eq!(from_bytes::<u64>(&[255; 11]), Err(Error::Invalid));
    assert!(from_bytes::<Shape>(&[9]).is_err());

    // Changes every byte of something valid in every way.
    let bytes = to_bytes(&everything()).unwrap();
    for i in 0..bytes.len() {
        for value in 0..=255 {
            let mut bytes = bytes.clone();
            bytes[i] = value;
            let _ = from_bytes::<Everything>(&bytes);
        }
    }
}
