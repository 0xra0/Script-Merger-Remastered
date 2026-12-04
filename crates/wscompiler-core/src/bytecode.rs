//! WitcherScript bytecode opcode and instruction decoding.
//!
//! Ported from `src/WSCompiler.Core/Bytecode.cs`. Runtime offsets deliberately
//! differ from encoded byte offsets for several operand kinds; this mirrors
//! the original VM layout rather than the on-disk representation.

use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Op {
    Nop = 0x00,
    Null = 0x01,
    IntOne = 0x02,
    IntZero = 0x03,
    IntConst = 0x04,
    ShortConst = 0x05,
    FloatConst = 0x06,
    StringConst = 0x07,
    NameConst = 0x08,
    ByteConst = 0x09,
    BoolTrue = 0x0A,
    BoolFalse = 0x0B,
    Line = 0x0C,
    Assign = 0x0D,
    Target = 0x0E,
    LocalVar = 0x0F,
    ParamVar = 0x10,
    ObjectVar = 0x11,
    BindableVar = 0x12,
    DefaultVar = 0x13,
    Switch = 0x14,
    SwitchLabel = 0x15,
    SwitchDefault = 0x16,
    Jump = 0x17,
    JumpIfFalse = 0x18,
    Skip = 0x19,
    Conditional = 0x1A,
    Constructor = 0x1B,
    FinalFunc = 0x1C,
    VirtualFunc = 0x1D,
    VirtualParentFunc = 0x1E,
    EntryFunc = 0x1F,
    ParamEnd = 0x20,
    Return = 0x21,
    StructMember = 0x22,
    Context = 0x23,
    TestEqual = 0x24,
    TestNotEqual = 0x25,
    New = 0x26,
    Delete = 0x27,
    This = 0x28,
    Parent = 0x29,
    SavePoint = 0x2A,
    SaveValue = 0x2B,
    SavePointEnd = 0x2C,
    ArrayClear = 0x2D,
    ArraySize = 0x2E,
    ArrayResize = 0x2F,
    ArrayFindFirst = 0x30,
    ArrayFindFirstFast = 0x31,
    ArrayFindLast = 0x32,
    ArrayFindLastFast = 0x33,
    ArrayContains = 0x34,
    ArrayContainsFast = 0x35,
    ArrayPushBack = 0x36,
    ArrayPopBack = 0x37,
    ArrayInsert = 0x38,
    ArrayRemove = 0x39,
    ArrayRemoveFast = 0x3A,
    ArrayGrow = 0x3B,
    ArrayErase = 0x3C,
    ArrayEraseFast = 0x3D,
    ArrayLast = 0x3E,
    ArrayElement = 0x3F,
    StaticArraySize = 0x40,
    StaticArrayFindFirst = 0x41,
    StaticArrayFindFirstFast = 0x42,
    StaticArrayFindLast = 0x43,
    StaticArrayFindLastFast = 0x44,
    StaticArrayContains = 0x45,
    StaticArrayContainsFast = 0x46,
    StaticArrayLast = 0x47,
    StaticArrayElement = 0x48,
    BoolToByte = 0x49,
    BoolToInt = 0x4A,
    BoolToFloat = 0x4B,
    BoolToString = 0x4C,
    ByteToBool = 0x4D,
    ByteToInt = 0x4E,
    ByteToFloat = 0x4F,
    ByteToString = 0x50,
    IntToBool = 0x51,
    IntToByte = 0x52,
    IntToFloat = 0x53,
    IntToString = 0x54,
    IntToEnum = 0x55,
    FloatToBool = 0x56,
    FloatToByte = 0x57,
    FloatToInt = 0x58,
    FloatToString = 0x59,
    NameToBool = 0x5A,
    NameToString = 0x5B,
    StringToBool = 0x5C,
    StringToByte = 0x5D,
    StringToInt = 0x5E,
    StringToFloat = 0x5F,
    ObjectToBool = 0x60,
    ObjectToString = 0x61,
    EnumToString = 0x62,
    EnumToInt = 0x63,
    DynamicCast = 0x64,
    TheGame = 0x65,
    ThePlayer = 0x66,
    TheCamera = 0x67,
    TheHud = 0x68,
    TheSound = 0x69,
    TheDebug = 0x6A,
    TheTimer = 0x6B,
    TheInput = 0x6C,
    TheTelemetry = 0x6D,
    MapClear = 0x6E,
    MapSize = 0x6F,
    MapContains = 0x70,
    MapErase = 0x71,
    MapElement = 0x72,
    MapTryGet = 0x73,
    MapKey = 0x74,
}

impl TryFrom<u8> for Op {
    type Error = BytecodeError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0x00 => Ok(Self::Nop),
            0x01 => Ok(Self::Null),
            0x02 => Ok(Self::IntOne),
            0x03 => Ok(Self::IntZero),
            0x04 => Ok(Self::IntConst),
            0x05 => Ok(Self::ShortConst),
            0x06 => Ok(Self::FloatConst),
            0x07 => Ok(Self::StringConst),
            0x08 => Ok(Self::NameConst),
            0x09 => Ok(Self::ByteConst),
            0x0A => Ok(Self::BoolTrue),
            0x0B => Ok(Self::BoolFalse),
            0x0C => Ok(Self::Line),
            0x0D => Ok(Self::Assign),
            0x0E => Ok(Self::Target),
            0x0F => Ok(Self::LocalVar),
            0x10 => Ok(Self::ParamVar),
            0x11 => Ok(Self::ObjectVar),
            0x12 => Ok(Self::BindableVar),
            0x13 => Ok(Self::DefaultVar),
            0x14 => Ok(Self::Switch),
            0x15 => Ok(Self::SwitchLabel),
            0x16 => Ok(Self::SwitchDefault),
            0x17 => Ok(Self::Jump),
            0x18 => Ok(Self::JumpIfFalse),
            0x19 => Ok(Self::Skip),
            0x1A => Ok(Self::Conditional),
            0x1B => Ok(Self::Constructor),
            0x1C => Ok(Self::FinalFunc),
            0x1D => Ok(Self::VirtualFunc),
            0x1E => Ok(Self::VirtualParentFunc),
            0x1F => Ok(Self::EntryFunc),
            0x20 => Ok(Self::ParamEnd),
            0x21 => Ok(Self::Return),
            0x22 => Ok(Self::StructMember),
            0x23 => Ok(Self::Context),
            0x24 => Ok(Self::TestEqual),
            0x25 => Ok(Self::TestNotEqual),
            0x26 => Ok(Self::New),
            0x27 => Ok(Self::Delete),
            0x28 => Ok(Self::This),
            0x29 => Ok(Self::Parent),
            0x2A => Ok(Self::SavePoint),
            0x2B => Ok(Self::SaveValue),
            0x2C => Ok(Self::SavePointEnd),
            0x2D => Ok(Self::ArrayClear),
            0x2E => Ok(Self::ArraySize),
            0x2F => Ok(Self::ArrayResize),
            0x30 => Ok(Self::ArrayFindFirst),
            0x31 => Ok(Self::ArrayFindFirstFast),
            0x32 => Ok(Self::ArrayFindLast),
            0x33 => Ok(Self::ArrayFindLastFast),
            0x34 => Ok(Self::ArrayContains),
            0x35 => Ok(Self::ArrayContainsFast),
            0x36 => Ok(Self::ArrayPushBack),
            0x37 => Ok(Self::ArrayPopBack),
            0x38 => Ok(Self::ArrayInsert),
            0x39 => Ok(Self::ArrayRemove),
            0x3A => Ok(Self::ArrayRemoveFast),
            0x3B => Ok(Self::ArrayGrow),
            0x3C => Ok(Self::ArrayErase),
            0x3D => Ok(Self::ArrayEraseFast),
            0x3E => Ok(Self::ArrayLast),
            0x3F => Ok(Self::ArrayElement),
            0x40 => Ok(Self::StaticArraySize),
            0x41 => Ok(Self::StaticArrayFindFirst),
            0x42 => Ok(Self::StaticArrayFindFirstFast),
            0x43 => Ok(Self::StaticArrayFindLast),
            0x44 => Ok(Self::StaticArrayFindLastFast),
            0x45 => Ok(Self::StaticArrayContains),
            0x46 => Ok(Self::StaticArrayContainsFast),
            0x47 => Ok(Self::StaticArrayLast),
            0x48 => Ok(Self::StaticArrayElement),
            0x49 => Ok(Self::BoolToByte),
            0x4A => Ok(Self::BoolToInt),
            0x4B => Ok(Self::BoolToFloat),
            0x4C => Ok(Self::BoolToString),
            0x4D => Ok(Self::ByteToBool),
            0x4E => Ok(Self::ByteToInt),
            0x4F => Ok(Self::ByteToFloat),
            0x50 => Ok(Self::ByteToString),
            0x51 => Ok(Self::IntToBool),
            0x52 => Ok(Self::IntToByte),
            0x53 => Ok(Self::IntToFloat),
            0x54 => Ok(Self::IntToString),
            0x55 => Ok(Self::IntToEnum),
            0x56 => Ok(Self::FloatToBool),
            0x57 => Ok(Self::FloatToByte),
            0x58 => Ok(Self::FloatToInt),
            0x59 => Ok(Self::FloatToString),
            0x5A => Ok(Self::NameToBool),
            0x5B => Ok(Self::NameToString),
            0x5C => Ok(Self::StringToBool),
            0x5D => Ok(Self::StringToByte),
            0x5E => Ok(Self::StringToInt),
            0x5F => Ok(Self::StringToFloat),
            0x60 => Ok(Self::ObjectToBool),
            0x61 => Ok(Self::ObjectToString),
            0x62 => Ok(Self::EnumToString),
            0x63 => Ok(Self::EnumToInt),
            0x64 => Ok(Self::DynamicCast),
            0x65 => Ok(Self::TheGame),
            0x66 => Ok(Self::ThePlayer),
            0x67 => Ok(Self::TheCamera),
            0x68 => Ok(Self::TheHud),
            0x69 => Ok(Self::TheSound),
            0x6A => Ok(Self::TheDebug),
            0x6B => Ok(Self::TheTimer),
            0x6C => Ok(Self::TheInput),
            0x6D => Ok(Self::TheTelemetry),
            0x6E => Ok(Self::MapClear),
            0x6F => Ok(Self::MapSize),
            0x70 => Ok(Self::MapContains),
            0x71 => Ok(Self::MapErase),
            0x72 => Ok(Self::MapElement),
            0x73 => Ok(Self::MapTryGet),
            0x74 => Ok(Self::MapKey),
            _ => Err(BytecodeError::UnknownOpcode(value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BytecodeError {
    Truncated,
    InvalidVariableLengthInteger,
    VariableLengthIntegerOutOfRange,
    InvalidStringLength,
    UnknownOpcode(u8),
    UnknownOpcodeAt(u8, usize),
    RuntimeOffsetOverflow,
}

impl fmt::Display for BytecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "Truncated bytecode."),
            Self::InvalidVariableLengthInteger => write!(f, "Invalid variable-length integer."),
            Self::VariableLengthIntegerOutOfRange => {
                write!(
                    f,
                    "Variable-length integer outside the signed 32-bit range."
                )
            }
            Self::InvalidStringLength => write!(f, "Invalid string length."),
            Self::UnknownOpcode(op) => write!(f, "Unknown opcode 0x{op:02X}."),
            Self::UnknownOpcodeAt(op, offset) => {
                write!(f, "Unknown opcode 0x{op:02X} at byte {offset}.")
            }
            Self::RuntimeOffsetOverflow => write!(f, "Runtime instruction offset overflow."),
        }
    }
}

impl Error for BytecodeError {}

#[derive(Debug, Clone, PartialEq)]
pub struct Instruction {
    pub op: Op,
    pub rt: i32,
    pub rt_end: i32,
    /// Integer operands in file order (names, types and functions are indices).
    pub args: Vec<i32>,
    pub text: Option<String>,
    pub float: f32,
}

impl Instruction {
    pub fn arg(&self, index: usize) -> i32 {
        self.args[index]
    }

    /// Jump offsets are relative to the in-memory runtime instruction layout.
    pub fn jump_target(&self) -> i32 {
        self.rt.wrapping_add(3).wrapping_add(self.args[0])
    }
}

pub fn is_known(raw: u8) -> bool {
    raw <= Op::MapKey as u8
}

pub fn operand_format(op: Op) -> &'static str {
    use Op::*;
    let format = match op {
        IntConst => "v",
        ShortConst => "h",
        FloatConst => "F",
        StringConst => "s",
        NameConst => "n",
        ByteConst => "b",
        Line => "vb",
        LocalVar | ParamVar => "n",
        ObjectVar | BindableVar | DefaultVar | StructMember => "nt",
        Switch => "th",
        SwitchLabel => "hh",
        Jump | JumpIfFalse | Skip | Context => "h",
        Conditional => "hh",
        Constructor => "vt",
        FinalFunc => "hhf",
        VirtualFunc | VirtualParentFunc => "hhn",
        EntryFunc => "hn",
        TestEqual | TestNotEqual | New | IntToEnum | EnumToString | EnumToInt | DynamicCast => "t",
        SavePoint => "hn",
        SaveValue => "n",
        _ => "",
    };
    if format.is_empty() {
        let raw = op as u8;
        if (Op::ArrayClear as u8..=Op::ArrayElement as u8).contains(&raw)
            || (Op::MapClear as u8..=Op::MapKey as u8).contains(&raw)
        {
            "t"
        } else {
            format
        }
    } else {
        format
    }
}

fn runtime_operand_size(op: Op, index: usize, encoded_size: i32) -> i32 {
    use Op::*;
    match (op, index) {
        (ObjectVar | BindableVar | DefaultVar | StructMember, 0) => 8,
        (ObjectVar | BindableVar | DefaultVar | StructMember, 1) => 0,
        (LocalVar | ParamVar, 0) => 8,
        (Constructor, 0) => 1,
        _ => encoded_size,
    }
}

/// Decode a signed WitcherScript variable-length integer.
///
/// The first byte carries a sign bit, continuation bit and six value bits;
/// subsequent bytes carry seven value bits. This is intentionally not LEB128.
pub fn read_vlq(data: &[u8], position: &mut usize) -> Result<i32, BytecodeError> {
    let first = *data.get(*position).ok_or(BytecodeError::Truncated)?;
    *position += 1;

    let negative = first & 0x80 != 0;
    let mut value = u64::from(first & 0x3F);

    if first & 0x40 != 0 {
        let mut shift = 6_u32;
        loop {
            if shift > 27 {
                return Err(BytecodeError::InvalidVariableLengthInteger);
            }
            let byte = *data.get(*position).ok_or(BytecodeError::Truncated)?;
            *position += 1;
            value |= u64::from(byte & 0x7F) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                break;
            }
        }
    }

    let maximum = if negative {
        2_147_483_648_u64
    } else {
        2_147_483_647_u64
    };
    if value > maximum {
        return Err(BytecodeError::VariableLengthIntegerOutOfRange);
    }

    let signed = if negative {
        -(value as i64)
    } else {
        value as i64
    };
    Ok(signed as i32)
}

fn take<'a>(
    data: &'a [u8],
    position: &mut usize,
    length: usize,
) -> Result<&'a [u8], BytecodeError> {
    let end = (*position)
        .checked_add(length)
        .filter(|end| *end <= data.len())
        .ok_or(BytecodeError::Truncated)?;
    let bytes = &data[*position..end];
    *position = end;
    Ok(bytes)
}

/// Decode the encoded instruction stream and compute VM/runtime offsets.
pub fn decode(code: &[u8]) -> Result<Vec<Instruction>, BytecodeError> {
    let mut instructions = Vec::new();
    let mut position = 0_usize;
    let mut runtime_position = 0_i32;

    while position < code.len() {
        let opcode_position = position;
        let raw = code[position];
        position += 1;
        let op = Op::try_from(raw).map_err(|_| {
            // Keep the source byte offset in the diagnostic, as the C# decoder does.
            BytecodeError::UnknownOpcodeAt(raw, opcode_position)
        })?;

        let format = operand_format(op);
        let mut args = Vec::with_capacity(format.len());
        let mut text = None;
        let mut float = 0.0_f32;
        let mut instruction_size = 1_i32;

        for (operand_index, kind) in format.chars().enumerate() {
            let encoded_size = match kind {
                'v' | 'n' | 't' | 'f' => {
                    args.push(read_vlq(code, &mut position)?);
                    match kind {
                        'n' | 'v' => 4,
                        _ => 8,
                    }
                }
                'h' => {
                    let bytes = take(code, &mut position, 2)?;
                    args.push(i32::from(i16::from_le_bytes([bytes[0], bytes[1]])));
                    2
                }
                'b' => {
                    args.push(i32::from(take(code, &mut position, 1)?[0]));
                    1
                }
                'F' => {
                    let bytes = take(code, &mut position, 4)?;
                    float = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                    4
                }
                's' => {
                    let raw_length = read_vlq(code, &mut position)?;
                    let length = raw_length
                        .checked_abs()
                        .ok_or(BytecodeError::InvalidStringLength)?
                        as usize;
                    let bytes = take(code, &mut position, length)?;
                    text = Some(String::from_utf8_lossy(bytes).into_owned());
                    4_i32
                        .checked_add(
                            i32::try_from(length)
                                .map_err(|_| BytecodeError::RuntimeOffsetOverflow)?,
                        )
                        .ok_or(BytecodeError::RuntimeOffsetOverflow)?
                }
                _ => return Err(BytecodeError::InvalidVariableLengthInteger),
            };

            instruction_size = instruction_size
                .checked_add(runtime_operand_size(op, operand_index, encoded_size))
                .ok_or(BytecodeError::RuntimeOffsetOverflow)?;
        }

        let runtime_end = runtime_position
            .checked_add(instruction_size)
            .ok_or(BytecodeError::RuntimeOffsetOverflow)?;
        instructions.push(Instruction {
            op,
            rt: runtime_position,
            rt_end: runtime_end,
            args,
            text,
            float,
        });
        runtime_position = runtime_end;
    }

    Ok(instructions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_integer_constant_and_runtime_offsets() {
        let decoded = decode(&[Op::IntConst as u8, 0x05]).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].op, Op::IntConst);
        assert_eq!(decoded[0].args, vec![5]);
        assert_eq!((decoded[0].rt, decoded[0].rt_end), (0, 5));
    }

    #[test]
    fn decodes_short_constant_as_signed_little_endian() {
        let decoded = decode(&[Op::ShortConst as u8, 0xFE, 0xFF]).unwrap();
        assert_eq!(decoded[0].args, vec![-2]);
        assert_eq!(decoded[0].rt_end, 3);
    }

    #[test]
    fn decodes_string_constant() {
        let decoded = decode(&[Op::StringConst as u8, 3, b'a', b'b', b'c']).unwrap();
        assert_eq!(decoded[0].text.as_deref(), Some("abc"));
        assert_eq!(decoded[0].rt_end, 8);
    }

    #[test]
    fn runtime_size_overrides_are_applied() {
        // ObjectVar stores a name and a type index, but the VM layout uses 8 + 0 bytes.
        let decoded = decode(&[Op::ObjectVar as u8, 0, 0]).unwrap();
        assert_eq!(decoded[0].rt_end, 9);
    }

    fn encode_vlq(value: i32) -> Vec<u8> {
        let negative = value < 0;
        let mut magnitude = value.unsigned_abs();
        let mut first = (magnitude & 0x3F) as u8;
        magnitude >>= 6;
        if magnitude != 0 {
            first |= 0x40;
        }
        if negative {
            first |= 0x80;
        }
        let mut result = vec![first];
        while magnitude != 0 {
            let mut byte = (magnitude & 0x7F) as u8;
            magnitude >>= 7;
            if magnitude != 0 {
                byte |= 0x80;
            }
            result.push(byte);
        }
        result
    }

    #[test]
    fn vlq_decodes_signed_32_bit_extremes() {
        for expected in [i32::MIN, -1, 0, 63, 64, i32::MAX] {
            let encoded = encode_vlq(expected);
            let mut position = 0;
            assert_eq!(read_vlq(&encoded, &mut position).unwrap(), expected);
            assert_eq!(position, encoded.len());
        }
    }
}
