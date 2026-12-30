//! Decode Capstone IDs once. Keep instruction identity independent of the
//! disassembler's spelling, and preserve prefixes even when it omits them.
use capstone::arch::x86::{X86Insn, X86Reg};
use capstone::{InsnId, RegId};
use std::fmt;

macro_rules! registers {
    ($($reg:ident => $id:ident),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
        pub enum Reg {
            #[default]
            Absent,
            $($reg,)*
            Other(u16),
        }

        impl From<RegId> for Reg {
            fn from(id: RegId) -> Self {
                match u32::from(id.0) {
                    X86Reg::X86_REG_INVALID => Self::Absent,
                    $(X86Reg::$id => Self::$reg,)*
                    _ => Self::Other(id.0),
                }
            }
        }
    };
}

registers! {
    AL => X86_REG_AL, CL => X86_REG_CL, DL => X86_REG_DL, BL => X86_REG_BL,
    AH => X86_REG_AH, CH => X86_REG_CH, DH => X86_REG_DH, BH => X86_REG_BH,
    AX => X86_REG_AX, CX => X86_REG_CX, DX => X86_REG_DX, BX => X86_REG_BX,
    SP => X86_REG_SP, BP => X86_REG_BP, SI => X86_REG_SI, DI => X86_REG_DI,
    ES => X86_REG_ES, CS => X86_REG_CS, SS => X86_REG_SS, DS => X86_REG_DS,
    FS => X86_REG_FS, GS => X86_REG_GS,
    EAX => X86_REG_EAX, ECX => X86_REG_ECX, EDX => X86_REG_EDX, EBX => X86_REG_EBX,
    ESP => X86_REG_ESP, EBP => X86_REG_EBP, ESI => X86_REG_ESI, EDI => X86_REG_EDI,
}

macro_rules! opcodes {
    ($($op:ident => $id:ident $text:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Opcode {
            Invalid,
            /// Borland INT 3Eh emulator function; the operand is its number.
            Fshortcut,
            /// The condition is the low nibble of the opcode byte.
            Setcc,
            // Capstone shares some of these IDs with SSE instructions.
            Movsd,
            Cmpsd,
            Stosd,
            Lodsd,
            Scasd,
            $($op,)*
            Other(X86Insn),
        }

        impl Opcode {
            pub fn name(self) -> &'static str {
                match self {
                    Self::Invalid => "invalid",
                    Self::Fshortcut => "fshortcut",
                    Self::Setcc => "setcc",
                    Self::Movsd => "movsd",
                    Self::Cmpsd => "cmpsd",
                    Self::Stosd => "stosd",
                    Self::Lodsd => "lodsd",
                    Self::Scasd => "scasd",
                    $(Self::$op => $text,)*
                    Self::Other(_) => "unsupported",
                }
            }

            fn from_id(id: InsnId) -> Self {
                match X86Insn::from(id.0) {
                    $(X86Insn::$id => Self::$op,)*
                    other => Self::Other(other),
                }
            }
        }
    };
}

opcodes! {
    Aaa => X86_INS_AAA "aaa", Aas => X86_INS_AAS "aas",
    Adc => X86_INS_ADC "adc", Add => X86_INS_ADD "add", And => X86_INS_AND "and",
    Bsf => X86_INS_BSF "bsf", Bsr => X86_INS_BSR "bsr", Bt => X86_INS_BT "bt",
    Btc => X86_INS_BTC "btc", Btr => X86_INS_BTR "btr", Bts => X86_INS_BTS "bts",
    Call => X86_INS_CALL "call", Cbw => X86_INS_CBW "cbw", Cdq => X86_INS_CDQ "cdq",
    Clc => X86_INS_CLC "clc", Cld => X86_INS_CLD "cld", Cli => X86_INS_CLI "cli",
    Cmc => X86_INS_CMC "cmc", Cmp => X86_INS_CMP "cmp",
    Cmpsb => X86_INS_CMPSB "cmpsb", Cmpsw => X86_INS_CMPSW "cmpsw",
    Cwd => X86_INS_CWD "cwd", Cwde => X86_INS_CWDE "cwde",
    Daa => X86_INS_DAA "daa", Das => X86_INS_DAS "das", Aam => X86_INS_AAM "aam",
    Dec => X86_INS_DEC "dec", Div => X86_INS_DIV "div", Enter => X86_INS_ENTER "enter",
    Fldcw => X86_INS_FLDCW "fldcw", Fninit => X86_INS_FNINIT "fninit",
    Fnstcw => X86_INS_FNSTCW "fnstcw", Hlt => X86_INS_HLT "hlt",
    // Capstone names some forms inconsistently. See fpu.rs.
    F2xm1 => X86_INS_F2XM1 "f2xm1", Fabs => X86_INS_FABS "fabs", Fadd => X86_INS_FADD "fadd",
    Fbld => X86_INS_FBLD "fbld", Fbstp => X86_INS_FBSTP "fbstp", Fchs => X86_INS_FCHS "fchs",
    Fcom => X86_INS_FCOM "fcom", Fcomp => X86_INS_FCOMP "fcomp",
    Fcompp => X86_INS_FCOMPP "fcompp", Fcos => X86_INS_FCOS "fcos",
    Fdecstp => X86_INS_FDECSTP "fdecstp", Fdisi => X86_INS_FDISI8087_NOP "fdisi",
    Fdiv => X86_INS_FDIV "fdiv", Fdivp => X86_INS_FDIVP "fdivp", Fdivr => X86_INS_FDIVR "fdivr",
    Fdivrp => X86_INS_FDIVRP "fdivrp", Feni => X86_INS_FENI8087_NOP "feni",
    Ffree => X86_INS_FFREE "ffree", Ffreep => X86_INS_FFREEP "ffreep",
    Fiadd => X86_INS_FIADD "fiadd", Ficom => X86_INS_FICOM "ficom",
    Ficomp => X86_INS_FICOMP "ficomp", Fidiv => X86_INS_FIDIV "fidiv",
    Fidivr => X86_INS_FIDIVR "fidivr", Fild => X86_INS_FILD "fild",
    Fimul => X86_INS_FIMUL "fimul", Fincstp => X86_INS_FINCSTP "fincstp",
    Fist => X86_INS_FIST "fist", Fistp => X86_INS_FISTP "fistp", Fisub => X86_INS_FISUB "fisub",
    Fisubr => X86_INS_FISUBR "fisubr", Fld => X86_INS_FLD "fld", Fld1 => X86_INS_FLD1 "fld1",
    Fldenv => X86_INS_FLDENV "fldenv", Fldl2e => X86_INS_FLDL2E "fldl2e",
    Fldl2t => X86_INS_FLDL2T "fldl2t", Fldlg2 => X86_INS_FLDLG2 "fldlg2",
    Fldln2 => X86_INS_FLDLN2 "fldln2", Fldpi => X86_INS_FLDPI "fldpi",
    Fldz => X86_INS_FLDZ "fldz", Fmul => X86_INS_FMUL "fmul", Fmulp => X86_INS_FMULP "fmulp",
    Fnclex => X86_INS_FNCLEX "fnclex", Fnop => X86_INS_FNOP "fnop",
    Fnsave => X86_INS_FNSAVE "fnsave", Fnstenv => X86_INS_FNSTENV "fnstenv",
    Fnstsw => X86_INS_FNSTSW "fnstsw", Fpatan => X86_INS_FPATAN "fpatan",
    Fprem => X86_INS_FPREM "fprem", Fprem1 => X86_INS_FPREM1 "fprem1",
    Fptan => X86_INS_FPTAN "fptan", Frndint => X86_INS_FRNDINT "frndint",
    Frstor => X86_INS_FRSTOR "frstor", Fscale => X86_INS_FSCALE "fscale",
    Fsetpm => X86_INS_FSETPM "fsetpm", Fsin => X86_INS_FSIN "fsin",
    Fsincos => X86_INS_FSINCOS "fsincos", Fsqrt => X86_INS_FSQRT "fsqrt",
    Fst => X86_INS_FST "fst", Fstp => X86_INS_FSTP "fstp", Fsub => X86_INS_FSUB "fsub",
    Fsubp => X86_INS_FSUBP "fsubp", Fsubr => X86_INS_FSUBR "fsubr",
    Fsubrp => X86_INS_FSUBRP "fsubrp", Ftst => X86_INS_FTST "ftst",
    Fucom => X86_INS_FUCOM "fucom", Fucomp => X86_INS_FUCOMP "fucomp",
    Fucompp => X86_INS_FUCOMPP "fucompp", Fxam => X86_INS_FXAM "fxam",
    Fxch => X86_INS_FXCH "fxch", Fxtract => X86_INS_FXTRACT "fxtract",
    Fyl2x => X86_INS_FYL2X "fyl2x", Fyl2xp1 => X86_INS_FYL2XP1 "fyl2xp1",
    Idiv => X86_INS_IDIV "idiv", Imul => X86_INS_IMUL "imul", In => X86_INS_IN "in",
    Inc => X86_INS_INC "inc", Int => X86_INS_INT "int", Int3 => X86_INS_INT3 "int3",
    Into => X86_INS_INTO "into", Iret => X86_INS_IRET "iret",
    Ja => X86_INS_JA "ja", Jae => X86_INS_JAE "jae", Jb => X86_INS_JB "jb",
    Jbe => X86_INS_JBE "jbe", Jcxz => X86_INS_JCXZ "jcxz", Jecxz => X86_INS_JECXZ "jecxz",
    Je => X86_INS_JE "je", Jg => X86_INS_JG "jg", Jge => X86_INS_JGE "jge",
    Jl => X86_INS_JL "jl", Jle => X86_INS_JLE "jle", Jmp => X86_INS_JMP "jmp",
    Jne => X86_INS_JNE "jne", Jno => X86_INS_JNO "jno", Jnp => X86_INS_JNP "jnp",
    Jns => X86_INS_JNS "jns", Jo => X86_INS_JO "jo", Jp => X86_INS_JP "jp",
    Js => X86_INS_JS "js", Lahf => X86_INS_LAHF "lahf", Lcall => X86_INS_LCALL "lcall",
    Lds => X86_INS_LDS "lds", Lea => X86_INS_LEA "lea", Leave => X86_INS_LEAVE "leave",
    Lfs => X86_INS_LFS "lfs", Lgs => X86_INS_LGS "lgs", Lss => X86_INS_LSS "lss",
    Les => X86_INS_LES "les", Ljmp => X86_INS_LJMP "ljmp",
    Lodsb => X86_INS_LODSB "lodsb", Lodsw => X86_INS_LODSW "lodsw",
    Loop => X86_INS_LOOP "loop", Loope => X86_INS_LOOPE "loope", Loopne => X86_INS_LOOPNE "loopne",
    Mov => X86_INS_MOV "mov", Movsb => X86_INS_MOVSB "movsb", Movsw => X86_INS_MOVSW "movsw",
    Movsx => X86_INS_MOVSX "movsx", Movzx => X86_INS_MOVZX "movzx",
    Mul => X86_INS_MUL "mul", Neg => X86_INS_NEG "neg", Nop => X86_INS_NOP "nop",
    Not => X86_INS_NOT "not", Or => X86_INS_OR "or", Out => X86_INS_OUT "out",
    Outsb => X86_INS_OUTSB "outsb",
    Pop => X86_INS_POP "pop", Popaw => X86_INS_POPAW "popaw", Popf => X86_INS_POPF "popf",
    Popal => X86_INS_POPAL "popal", Popfd => X86_INS_POPFD "popfd",
    Pushal => X86_INS_PUSHAL "pushal", Pushfd => X86_INS_PUSHFD "pushfd",
    Push => X86_INS_PUSH "push", Pushaw => X86_INS_PUSHAW "pushaw", Pushf => X86_INS_PUSHF "pushf",
    Rcl => X86_INS_RCL "rcl", Rcr => X86_INS_RCR "rcr", Ret => X86_INS_RET "ret",
    Retf => X86_INS_RETF "retf", Rol => X86_INS_ROL "rol", Ror => X86_INS_ROR "ror",
    Sahf => X86_INS_SAHF "sahf", Sal => X86_INS_SAL "sal", Sar => X86_INS_SAR "sar",
    Sbb => X86_INS_SBB "sbb", Scasb => X86_INS_SCASB "scasb", Scasw => X86_INS_SCASW "scasw",
    Shl => X86_INS_SHL "shl", Shld => X86_INS_SHLD "shld", Shr => X86_INS_SHR "shr",
    Shrd => X86_INS_SHRD "shrd", Stc => X86_INS_STC "stc", Std => X86_INS_STD "std",
    Sti => X86_INS_STI "sti", Stosb => X86_INS_STOSB "stosb", Stosw => X86_INS_STOSW "stosw",
    Sub => X86_INS_SUB "sub", Test => X86_INS_TEST "test", Wait => X86_INS_WAIT "wait",
    Xchg => X86_INS_XCHG "xchg", Xlatb => X86_INS_XLATB "xlatb", Xor => X86_INS_XOR "xor",
}

impl fmt::Display for Opcode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Other(id) => write!(f, "{id:?}"),
            op => f.write_str(op.name()),
        }
    }
}

impl Opcode {
    pub fn is_call(self) -> bool {
        matches!(self, Self::Call | Self::Lcall)
    }

    pub fn is_jump(self) -> bool {
        matches!(self, Self::Jmp | Self::Ljmp)
    }

    pub fn is_return(self) -> bool {
        matches!(self, Self::Ret | Self::Retf | Self::Iret)
    }

    pub fn is_interrupt(self) -> bool {
        matches!(self, Self::Int | Self::Int3 | Self::Into)
    }

    pub fn terminal(self) -> bool {
        self.is_jump() || self.is_return() || self == Self::Hlt
    }

    pub fn control(self) -> bool {
        self.terminal()
            || self.conditional()
            || self.is_call()
            || self.is_interrupt()
            || matches!(self, Self::Popf | Self::Popfd)
    }

    pub fn is_jcc(self) -> bool {
        use Opcode::*;
        matches!(
            self,
            Ja | Jae
                | Jb
                | Jbe
                | Jcxz
                | Jecxz
                | Je
                | Jg
                | Jge
                | Jl
                | Jle
                | Jne
                | Jno
                | Jnp
                | Jns
                | Jo
                | Jp
                | Js
        )
    }

    pub fn conditional(self) -> bool {
        self.is_jcc() || matches!(self, Self::Loop | Self::Loope | Self::Loopne)
    }

    pub fn is_string(self) -> bool {
        use Opcode::*;
        matches!(
            self,
            Movsb | Movsw | Movsd | Stosb | Stosw | Stosd | Lodsb | Lodsw | Lodsd | Outsb
        ) || self.compares()
    }

    /// REP on these strings also tests ZF.
    pub(crate) fn compares(self) -> bool {
        use Opcode::*;
        matches!(self, Cmpsb | Cmpsw | Cmpsd | Scasb | Scasw | Scasd)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Size {
    #[default]
    Word,
    Dword,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    None,
    Rep,
    Repe,
    Repne,
}

impl Repeat {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Rep => "rep ",
            Self::Repe => "repe ",
            Self::Repne => "repne ",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Prefixes {
    pub segment: Reg,
    pub repeat: Repeat,
    pub operand: Size,
    pub address: Size,
    pub lock: bool,
}

pub(crate) fn decode(id: InsnId, bytes: &[u8]) -> Option<(Opcode, Prefixes, &[u8])> {
    decode_mode(id, bytes, Size::Word)
}

pub(crate) fn decode_mode(
    id: InsnId,
    bytes: &[u8],
    default: Size,
) -> Option<(Opcode, Prefixes, &[u8])> {
    use Opcode::*;
    let mut p = Prefixes {
        operand: default,
        address: default,
        ..Default::default()
    };
    let other = match default {
        Size::Word => Size::Dword,
        Size::Dword => Size::Word,
    };
    let mut body = bytes;
    while let [first, rest @ ..] = body {
        match first {
            0x26 => p.segment = Reg::ES,
            0x2e => p.segment = Reg::CS,
            0x36 => p.segment = Reg::SS,
            0x3e => p.segment = Reg::DS,
            0x64 => p.segment = Reg::FS,
            0x65 => p.segment = Reg::GS,
            0x66 => p.operand = other,
            0x67 => p.address = other,
            0xf0 => p.lock = true,
            0xf2 => p.repeat = Repeat::Repne,
            0xf3 => p.repeat = Repeat::Rep,
            _ => break,
        }
        body = rest;
    }
    // Mode16 sometimes reports the 32-bit alias for an implicit operand.
    let opcode = match (body.first()?, p.operand) {
        (0x98, Size::Word) => Cbw,
        (0x98, Size::Dword) => Cwde,
        (0x99, Size::Word) => Cwd,
        (0x99, Size::Dword) => Cdq,
        (0xa5, Size::Dword) => Movsd,
        (0xa7, Size::Dword) => Cmpsd,
        (0xab, Size::Dword) => Stosd,
        (0xad, Size::Dword) => Lodsd,
        (0xaf, Size::Dword) => Scasd,
        (0x0f, _) if matches!(body, [_, 0x90..=0x9f, ..]) => Setcc,
        _ => Opcode::from_id(id),
    };
    if p.repeat == Repeat::Rep && opcode.compares() {
        p.repeat = Repeat::Repe;
    }
    Some((opcode, p, body))
}
