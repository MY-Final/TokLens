//! Minimal, allocation-free protobuf wire reader for Antigravity metadata.
//!
//! Only the messages registered in `docs/data-source-research.md` are decoded.
//! Unknown fields are skipped; malformed lengths or groups reject the record so
//! the caller can count it as unparsed instead of inventing values.

pub(super) struct DecodeError;

pub(super) enum Value<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed,
}

pub(super) struct Field<'a> {
    pub number: u32,
    pub value: Value<'a>,
}

fn varint(bytes: &[u8], offset: &mut usize) -> Result<u64, DecodeError> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.get(*offset).ok_or(DecodeError)?;
        *offset += 1;
        if shift == 63 && byte > 1 {
            return Err(DecodeError);
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(DecodeError)
}

pub(super) fn fields(bytes: &[u8]) -> Result<Vec<Field<'_>>, DecodeError> {
    let mut offset = 0usize;
    let mut fields = Vec::new();
    while offset < bytes.len() {
        let key = varint(bytes, &mut offset)?;
        let number = u32::try_from(key >> 3).map_err(|_| DecodeError)?;
        if number == 0 {
            return Err(DecodeError);
        }
        let value = match key & 7 {
            0 => Value::Varint(varint(bytes, &mut offset)?),
            1 => {
                offset = offset
                    .checked_add(8)
                    .filter(|end| *end <= bytes.len())
                    .ok_or(DecodeError)?;
                Value::Fixed
            }
            2 => {
                let length =
                    usize::try_from(varint(bytes, &mut offset)?).map_err(|_| DecodeError)?;
                let end = offset
                    .checked_add(length)
                    .filter(|end| *end <= bytes.len())
                    .ok_or(DecodeError)?;
                let value = &bytes[offset..end];
                offset = end;
                Value::Bytes(value)
            }
            5 => {
                offset = offset
                    .checked_add(4)
                    .filter(|end| *end <= bytes.len())
                    .ok_or(DecodeError)?;
                Value::Fixed
            }
            // Groups are not used by the registered messages and would need
            // nesting-aware skipping; reject them instead of misparsing.
            _ => return Err(DecodeError),
        };
        fields.push(Field { number, value });
    }
    Ok(fields)
}

pub(super) fn bytes_field<'a>(fields: &'a [Field<'a>], number: u32) -> Option<&'a [u8]> {
    fields.iter().find_map(|field| {
        (field.number == number)
            .then_some(&field.value)
            .and_then(|value| match value {
                Value::Bytes(bytes) => Some(*bytes),
                _ => None,
            })
    })
}

pub(super) fn string_field<'a>(fields: &'a [Field<'a>], number: u32) -> Option<&'a str> {
    std::str::from_utf8(bytes_field(fields, number)?)
        .ok()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

pub(super) fn varint_field(fields: &[Field<'_>], number: u32) -> Option<u64> {
    fields.iter().find_map(|field| match field.value {
        Value::Varint(value) if field.number == number => Some(value),
        _ => None,
    })
}

/// Repeated integers may be packed (`wire 2`) or emitted one by one (`wire 0`).
pub(super) fn repeated_varints(fields: &[Field<'_>], number: u32) -> Result<Vec<u64>, DecodeError> {
    let mut values = Vec::new();
    for field in fields.iter().filter(|field| field.number == number) {
        match field.value {
            Value::Varint(value) => values.push(value),
            Value::Bytes(bytes) => {
                let mut offset = 0usize;
                while offset < bytes.len() {
                    values.push(varint(bytes, &mut offset)?);
                }
            }
            Value::Fixed => {}
        }
    }
    Ok(values)
}

/// `google.protobuf.Timestamp` → Unix milliseconds. Zero/negative seconds mean
/// "unset" in the client's stored rows.
pub(super) fn timestamp(bytes: &[u8]) -> Option<i64> {
    let fields = fields(bytes).ok()?;
    let seconds = i64::try_from(varint_field(&fields, 1)?).ok()?;
    let nanos = i64::try_from(varint_field(&fields, 2).unwrap_or(0)).ok()?;
    if seconds <= 0 || !(0..1_000_000_000).contains(&nanos) {
        return None;
    }
    seconds.checked_mul(1000)?.checked_add(nanos / 1_000_000)
}

/// Bounds used by SQLite INTEGER bindings; larger values are treated as malformed.
pub(super) fn counter(value: u64) -> Result<u64, DecodeError> {
    (value <= i64::MAX as u64)
        .then_some(value)
        .ok_or(DecodeError)
}
