//! WitcherScript instruction emission and `.rsblob` byte writers.
//!
//! Ported from `src/WSCompiler.Core/Standalone/Emit.cs`. Runtime offsets are
//! deliberately calculated separately from serialized byte positions because
//! the VM's in-memory operand sizes differ from the compact on-disk encoding.

use crate::bytecode::Op;

#[derive(Debug, Clone, PartialEq)]
pub struct Ins {
    pub op: Op,
    pub a: i32,
    pub b: i32,
    pub c: i32,
    pub text: Option<String>,
    pub float: f32,
    /// In-memory jump/skip offset. It is resolved by the code generator.
    pub offset: i32,
}

impl Ins {
    pub fn new(op: Op) -> Self {
        Self {
            op,
            a: 0,
            b: 0,
            c: 0,
            text: None,
            float: 0.0,
            offset: 0,
        }
    }

    /// Runtime instruction size used by jump calculations and function headers.
    pub fn runtime_size(&self) -> i32 {
        let operands = match self.op {
            Op::IntConst | Op::FloatConst | Op::NameConst => 4,
            Op::ShortConst => 2,
            Op::ByteConst => 1,
            Op::StringConst => 4 + self.text.as_deref().unwrap_or("").len() as i32,
            Op::Line => 5,
            Op::LocalVar | Op::ParamVar => 8,
            Op::ObjectVar | Op::BindableVar | Op::DefaultVar | Op::StructMember => 8,
            Op::Switch => 8 + 2,
            Op::SwitchLabel => 4,
            Op::Jump | Op::JumpIfFalse | Op::Skip => 2,
            Op::Conditional => 4,
            Op::Constructor => 1 + 8,
            Op::FinalFunc => 2 + 2 + 8,
            Op::VirtualFunc | Op::VirtualParentFunc => 2 + 2 + 4,
            Op::EntryFunc => 2 + 4,
            Op::Context => 2,
            Op::TestEqual | Op::TestNotEqual | Op::New => 8,
            Op::SavePoint => 2 + 4,
            Op::SaveValue => 4,
            Op::IntToEnum | Op::EnumToString | Op::EnumToInt | Op::DynamicCast => 8,
            op if is_array_operand(op) => 8,
            op if is_map_operand(op) => 8,
            _ => 0,
        };
        1 + operands
    }
}

/// Named aliases retained from the C# `MapOp` helper.
pub struct MapOp;

impl MapOp {
    pub const CLEAR: Op = Op::MapClear;
    pub const SIZE: Op = Op::MapSize;
    pub const CONTAINS: Op = Op::MapContains;
    pub const ERASE: Op = Op::MapErase;
    pub const ELEMENT: Op = Op::MapElement;
    pub const TRY_GET: Op = Op::MapTryGet;
    pub const KEY: Op = Op::MapKey;
}

/// Function-reference encoding used by the standalone assembler.
pub struct FuncRef;

impl FuncRef {
    pub const CURRENT: i32 = -1;

    pub fn import(table_index: i32) -> i32 {
        table_index + 1
    }

    pub fn operator(operator_index: i32) -> i32 {
        -operator_index - 2
    }
}

/// Little-endian writer for the binary encodings consumed by `ScriptBlob`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlobWriter {
    bytes: Vec<u8>,
}

impl BlobWriter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn to_array(&self) -> Vec<u8> {
        self.bytes.clone()
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub fn u8(&mut self, value: i32) {
        self.bytes.push(value as u8);
    }

    pub fn u16(&mut self, value: i32) {
        self.u8(value);
        self.u8(value >> 8);
    }

    pub fn u32(&mut self, value: u32) {
        self.u16((value & 0xffff) as i32);
        self.u16((value >> 16) as i32);
    }

    pub fn f32(&mut self, value: f32) {
        self.u32(value.to_bits());
    }

    pub fn bytes(&mut self, data: &[u8]) {
        self.bytes.extend_from_slice(data);
    }

    /// REDkit signed varint: six initial magnitude bits, followed by seven-bit
    /// groups. Zero is intentionally encoded with the negative sign bit.
    pub fn compressed(&mut self, value: i32) {
        let sign = if value <= 0 { 0x80 } else { 0 };
        let mut magnitude = if value < 0 {
            (-(value as i64)) as u32
        } else {
            value as u32
        };
        let first = sign | (magnitude & 0x3f) as i32;
        magnitude >>= 6;
        if magnitude == 0 {
            self.u8(first);
            return;
        }

        self.u8(first | 0x40);
        while magnitude > 0x7f {
            self.u8((magnitude & 0x7f) as i32 | 0x80);
            magnitude >>= 7;
        }
        self.u8(magnitude as i32);
    }

    pub fn string(&mut self, value: &str) {
        let data = value.as_bytes();
        self.compressed(-(data.len() as i32));
        self.bytes(data);
    }
}

/// Opcode groups that carry a single type-table operand.
pub fn is_array_operand(op: Op) -> bool {
    let value = op as u8;
    value >= Op::ArrayClear as u8 && value <= Op::ArrayElement as u8
}

pub fn is_map_operand(op: Op) -> bool {
    matches!(
        op,
        Op::MapClear
            | Op::MapSize
            | Op::MapContains
            | Op::MapErase
            | Op::MapElement
            | Op::MapTryGet
            | Op::MapKey
    )
}

/// Writes instruction operands using the same compact encodings as the C# writer.
pub struct Emit;

impl Emit {
    pub fn write(writer: &mut BlobWriter, instruction: &Ins) {
        let ins = instruction;
        writer.u8(ins.op as i32);
        match ins.op {
            Op::IntConst => writer.compressed(ins.a),
            Op::ShortConst => writer.u16(ins.a),
            Op::FloatConst => writer.f32(ins.float),
            Op::StringConst => {
                let data = ins.text.as_deref().unwrap_or("").as_bytes();
                writer.compressed(data.len() as i32);
                writer.bytes(data);
            }
            Op::NameConst => writer.compressed(ins.a),
            Op::ByteConst => writer.u8(ins.a),
            Op::Line => {
                writer.compressed(ins.a);
                writer.u8(ins.b);
            }
            Op::LocalVar | Op::ParamVar => writer.compressed(ins.a),
            Op::ObjectVar | Op::BindableVar | Op::DefaultVar | Op::StructMember => {
                writer.compressed(ins.a);
                writer.compressed(ins.b);
            }
            Op::Switch => {
                writer.compressed(ins.a);
                writer.u16(ins.b);
            }
            Op::SwitchLabel => {
                writer.u16(ins.a);
                writer.u16(ins.b);
            }
            Op::Jump | Op::JumpIfFalse | Op::Skip | Op::Context => writer.u16(ins.a),
            Op::Conditional => {
                writer.u16(ins.a);
                writer.u16(ins.b);
            }
            Op::Constructor => {
                writer.u8(ins.a);
                writer.compressed(ins.b);
            }
            Op::FinalFunc => {
                writer.u16(ins.a);
                writer.u16(ins.b);
                writer.compressed(ins.c);
            }
            Op::VirtualFunc | Op::VirtualParentFunc => {
                writer.u16(ins.a);
                writer.u16(ins.b);
                writer.compressed(ins.c);
            }
            Op::EntryFunc => {
                writer.u16(ins.a);
                writer.compressed(ins.c);
            }
            Op::TestEqual
            | Op::TestNotEqual
            | Op::New
            | Op::IntToEnum
            | Op::EnumToString
            | Op::EnumToInt
            | Op::DynamicCast => writer.compressed(ins.a),
            op if is_array_operand(op) || is_map_operand(op) => writer.compressed(ins.a),
            Op::SavePoint => {
                writer.u16(ins.a);
                writer.compressed(ins.c);
            }
            Op::SaveValue => writer.compressed(ins.a),
            _ => {}
        }
    }

    /// Serialize a function body. The leading size is the sum of VM runtime
    /// instruction sizes, not the number of bytes emitted below it.
    pub fn function(code: &[Ins]) -> Vec<u8> {
        let runtime_size = code
            .iter()
            .try_fold(0_i32, |total, instruction| {
                total.checked_add(instruction.runtime_size())
            })
            .expect("function runtime size exceeds the signed 32-bit range");
        let mut writer = BlobWriter::new();
        writer.u32(runtime_size as u32);
        for instruction in code {
            Self::write(&mut writer, instruction);
        }
        writer.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_values_match_redkit_sign_and_continuation_bits() {
        let cases: &[(i32, &[u8])] = &[
            (0, &[0x80]),
            (1, &[0x01]),
            (-1, &[0x81]),
            (63, &[0x3f]),
            (64, &[0x40, 0x01]),
            (-64, &[0xc0, 0x01]),
            (127, &[0x7f, 0x01]),
            (128, &[0x40, 0x02]),
            (-128, &[0xc0, 0x02]),
            (i32::MAX, &[0x7f, 0xff, 0xff, 0xff, 0x0f]),
            (i32::MIN, &[0xc0, 0x80, 0x80, 0x80, 0x10]),
        ];
        for (value, expected) in cases {
            let mut writer = BlobWriter::new();
            writer.compressed(*value);
            assert_eq!(writer.to_array(), expected.to_vec(), "value {value}");
        }
    }

    #[test]
    fn strings_use_negative_byte_length_and_utf8_payload() {
        let mut writer = BlobWriter::new();
        writer.string("Aé");
        assert_eq!(writer.to_array(), vec![0x83, b'A', 0xc3, 0xa9]);

        let mut empty = BlobWriter::new();
        empty.string("");
        assert_eq!(empty.to_array(), vec![0x80]);
    }

    #[test]
    fn runtime_size_uses_utf8_byte_count_and_vm_operand_widths() {
        let mut string = Ins::new(Op::StringConst);
        string.text = Some("é".to_owned());
        assert_eq!(string.runtime_size(), 7);

        assert_eq!(Ins::new(Op::LocalVar).runtime_size(), 9);
        assert_eq!(Ins::new(Op::Switch).runtime_size(), 11);
        assert_eq!(Ins::new(Op::Constructor).runtime_size(), 10);
        assert_eq!(Ins::new(Op::MapTryGet).runtime_size(), 9);
        assert_eq!(Ins::new(Op::Nop).runtime_size(), 1);
    }

    #[test]
    fn instruction_writer_uses_opcode_specific_operand_order() {
        let mut instruction = Ins::new(Op::FinalFunc);
        instruction.a = 0x1234;
        instruction.b = 0x5678;
        instruction.c = 3;
        let mut writer = BlobWriter::new();
        Emit::write(&mut writer, &instruction);
        assert_eq!(
            writer.to_array(),
            vec![Op::FinalFunc as u8, 0x34, 0x12, 0x78, 0x56, 0x03]
        );
    }

    #[test]
    fn function_header_contains_runtime_size_not_encoded_length() {
        let mut instruction = Ins::new(Op::LocalVar);
        instruction.a = 1;
        let bytes = Emit::function(&[instruction]);
        assert_eq!(&bytes[..4], &9_u32.to_le_bytes());
        assert_eq!(bytes.len(), 6);
    }

    #[test]
    fn function_reference_sentinels_match_csharp_contract() {
        assert_eq!(FuncRef::import(0), 1);
        assert_eq!(FuncRef::CURRENT, -1);
        assert_eq!(FuncRef::operator(0), -2);
        assert_eq!(FuncRef::operator(7), -9);
    }
}
