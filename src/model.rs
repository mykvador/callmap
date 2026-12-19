use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Kind {
    File = 0,
    Function = 1,
    Struct = 2,
    Union = 3,
    Enum = 4,
    Enumerator = 5,
    Field = 6,
    Typedef = 7,
    Global = 8,
    Macro = 9,
    Param = 10,
    Local = 11,
}

impl Kind {
    pub fn from_u8(v: u8) -> Kind {
        use Kind::*;
        match v {
            0 => File,
            1 => Function,
            2 => Struct,
            3 => Union,
            4 => Enum,
            5 => Enumerator,
            6 => Field,
            7 => Typedef,
            8 => Global,
            9 => Macro,
            10 => Param,
            _ => Local,
        }
    }

    /// Something a function pointer can live in.
    pub fn is_slot(self) -> bool {
        matches!(self, Kind::Field | Kind::Global | Kind::Param | Kind::Local)
    }
}

pub mod role {
    pub const DEF: u16 = 1 << 0;
    pub const DECL: u16 = 1 << 1;
    pub const CALL: u16 = 1 << 2;
    pub const READ: u16 = 1 << 3;
    pub const WRITE: u16 = 1 << 4;
    pub const ADDR: u16 = 1 << 5;
    pub const TYPE: u16 = 1 << 6;
    pub const EXPAND: u16 = 1 << 7;
    pub const INCLUDE: u16 = 1 << 8;
    /// The reference comes out of a macro body; the span covers the macro name.
    pub const MACRO: u16 = 1 << 9;
}

pub mod flag {
    pub const STATIC: u8 = 1 << 0;
    pub const DEFINED: u8 = 1 << 1;
    pub const FUNCTION_LIKE: u8 = 1 << 2;
    /// Declared outside the indexed tree, e.g. libc.
    pub const EXTERNAL: u8 = 1 << 3;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum EdgeKind {
    Call = 1,
    CallVia = 2,
    Holds = 3,
    Use = 4,
    Type = 5,
    Include = 6,
}

impl EdgeKind {
    pub fn classify(role: u16, target: Kind) -> Option<EdgeKind> {
        if role & (role::DEF | role::DECL) != 0 {
            return None;
        }
        Some(if role & role::INCLUDE != 0 {
            EdgeKind::Include
        } else if role & role::CALL != 0 {
            if target == Kind::Function {
                EdgeKind::Call
            } else {
                EdgeKind::CallVia
            }
        } else if role & role::TYPE != 0 {
            EdgeKind::Type
        } else {
            EdgeKind::Use
        })
    }
}
