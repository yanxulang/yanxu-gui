use crate::abi::*;
use crate::model::Data;
use std::collections::BTreeMap;

const MAX_VALUE_ELEMENTS: usize = 65_536;
const MAX_TOTAL_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct DecodeBudget {
    elements: usize,
    bytes: usize,
}

impl DecodeBudget {
    fn add_element(&mut self) -> Result<(), &'static str> {
        self.elements = self.elements.checked_add(1).ok_or("GUI_VALUE_LIMIT")?;
        (self.elements <= MAX_VALUE_ELEMENTS)
            .then_some(())
            .ok_or("GUI_VALUE_LIMIT")
    }

    fn add_bytes(&mut self, bytes: usize) -> Result<(), &'static str> {
        self.bytes = self.bytes.checked_add(bytes).ok_or("GUI_VALUE_LIMIT")?;
        (self.bytes <= MAX_TOTAL_BYTES)
            .then_some(())
            .ok_or("GUI_VALUE_LIMIT")
    }
}

pub unsafe fn decode_arguments(
    arguments: *const Value,
    count: usize,
) -> Result<Vec<Data>, &'static str> {
    if count > MAX_VALUE_ELEMENTS || (count > 0 && arguments.is_null()) {
        return Err("GUI_VALUE_LIMIT");
    }
    let arguments = if count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(arguments, count) }
    };
    let mut budget = DecodeBudget::default();
    arguments
        .iter()
        .map(|value| unsafe { decode_value(value, 0, &mut budget) })
        .collect()
}

unsafe fn decode_value(
    value: &Value,
    depth: usize,
    budget: &mut DecodeBudget,
) -> Result<Data, &'static str> {
    if depth > 64 {
        return Err("GUI_VALUE_LIMIT");
    }
    budget.add_element()?;
    Ok(match value.kind {
        NULL => Data::Nil,
        BOOL => Data::Bool(value.flags & FLAG_TRUE != 0),
        INTEGER => Data::Integer(unsafe { value.data.integer }),
        NUMBER => {
            let number = unsafe { value.data.number };
            if !number.is_finite() {
                return Err("GUI_VALUE_TYPE");
            }
            Data::Number(number)
        }
        STRING => Data::String(
            String::from_utf8(unsafe { copy_bytes(value, 4 * 1024 * 1024, budget) }?)
                .map_err(|_| "GUI_VALUE_UTF8")?,
        ),
        BYTES => Data::Bytes(unsafe { copy_bytes(value, MAX_TOTAL_BYTES, budget) }?),
        ARRAY => {
            let count = usize::try_from(value.length).map_err(|_| "GUI_VALUE_LIMIT")?;
            let values = unsafe { value_slice(value.data.items, count) }?;
            Data::Array(
                values
                    .iter()
                    .map(|value| unsafe { decode_value(value, depth + 1, budget) })
                    .collect::<Result<Vec<_>, _>>()?,
            )
        }
        MAP => {
            let count = usize::try_from(value.length).map_err(|_| "GUI_VALUE_LIMIT")?;
            let item_count = count.checked_mul(2).ok_or("GUI_VALUE_LIMIT")?;
            let values = unsafe { value_slice(value.data.items, item_count) }?;
            let mut map = BTreeMap::new();
            for pair in values.as_chunks::<2>().0 {
                let Data::String(key) = (unsafe { decode_value(&pair[0], depth + 1, budget) })?
                else {
                    return Err("GUI_VALUE_TYPE");
                };
                let value = unsafe { decode_value(&pair[1], depth + 1, budget) }?;
                if map.insert(key, value).is_some() {
                    return Err("GUI_VALUE_TYPE");
                }
            }
            Data::Map(map)
        }
        RESOURCE if value.flags & FLAG_RESOURCE_HANDLE != 0 => {
            Data::Resource(unsafe { value.data.handle })
        }
        CALLBACK => Data::Callback(unsafe { value.data.handle }),
        _ => return Err("GUI_VALUE_TYPE"),
    })
}

unsafe fn copy_bytes(
    value: &Value,
    limit: usize,
    budget: &mut DecodeBudget,
) -> Result<Vec<u8>, &'static str> {
    let length = usize::try_from(value.length).map_err(|_| "GUI_VALUE_LIMIT")?;
    if length > limit {
        return Err("GUI_VALUE_LIMIT");
    }
    budget.add_bytes(length)?;
    if length == 0 {
        return Ok(Vec::new());
    }
    let pointer = unsafe { value.data.bytes };
    if pointer.is_null() {
        return Err("GUI_VALUE_TYPE");
    }
    Ok(unsafe { std::slice::from_raw_parts(pointer, length) }.to_vec())
}

unsafe fn value_slice<'a>(
    pointer: *const Value,
    length: usize,
) -> Result<&'a [Value], &'static str> {
    if length > MAX_VALUE_ELEMENTS {
        return Err("GUI_VALUE_LIMIT");
    }
    if length == 0 {
        return Ok(&[]);
    }
    if pointer.is_null() {
        return Err("GUI_VALUE_TYPE");
    }
    Ok(unsafe { std::slice::from_raw_parts(pointer, length) })
}

fn data_to_sdk_value(data: Data) -> yanxu_native_sdk::SdkValue {
    use yanxu_native_sdk::SdkValue;

    match data {
        Data::Nil => SdkValue::Null,
        Data::Bool(value) => SdkValue::Bool(value),
        Data::Integer(value) => SdkValue::Integer(value),
        Data::Number(value) => SdkValue::Number(value),
        Data::String(value) => SdkValue::String(value),
        Data::Bytes(value) => SdkValue::Bytes(value),
        Data::Array(values) => SdkValue::Array(values.into_iter().map(data_to_sdk_value).collect()),
        Data::Map(values) => SdkValue::Map(
            values
                .into_iter()
                .map(|(key, value)| (SdkValue::String(key), data_to_sdk_value(value)))
                .collect(),
        ),
        Data::Resource(handle) => SdkValue::ResourceHandle(handle),
        Data::Callback(handle) => SdkValue::Callback(handle),
    }
}

pub fn encode_data(data: Data) -> Value {
    data_to_sdk_value(data).into_raw()
}

pub use yanxu_native_sdk::free_raw_value as free_value;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrowed_resource_handles_are_not_freed_as_owned_descriptors() {
        let handle = u64::MAX - 1;
        let mut value = encode_data(Data::Resource(handle));

        assert_eq!(value.kind, RESOURCE);
        assert_eq!(value.flags, FLAG_RESOURCE_HANDLE);
        assert_eq!(unsafe { value.data.handle }, handle);

        unsafe { free_value(&mut value) };

        assert_eq!(value.kind, NULL);
        assert_eq!(value.flags, 0);
        assert_eq!(value.length, 0);
    }

    #[test]
    fn aggregate_element_limit_applies_across_nested_values() {
        let children = vec![Value::default(); MAX_VALUE_ELEMENTS];
        let root = Value {
            kind: ARRAY,
            length: children.len() as u64,
            data: ValueData {
                items: children.as_ptr(),
            },
            ..Value::default()
        };

        assert_eq!(
            unsafe { decode_arguments(&raw const root, 1) },
            Err("GUI_VALUE_LIMIT")
        );
    }

    #[test]
    fn aggregate_byte_limit_cannot_be_bypassed_with_multiple_values() {
        let bytes = vec![0_u8; MAX_TOTAL_BYTES / 2 + 1];
        let value = Value {
            kind: BYTES,
            length: bytes.len() as u64,
            data: ValueData {
                bytes: bytes.as_ptr(),
            },
            ..Value::default()
        };
        let arguments = [value, value];

        assert_eq!(
            unsafe { decode_arguments(arguments.as_ptr(), arguments.len()) },
            Err("GUI_VALUE_LIMIT")
        );
    }
}
