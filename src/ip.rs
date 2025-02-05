use std::{collections::BTreeMap, fmt::Display, iter, str::FromStr};

use serde_derive::Deserialize;

mod serde_str {
    use std::fmt::Display;
    use std::str::FromStr;

    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer, T: Display>(
        value: &T,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&value.to_string())
    }
    pub fn deserialize<'de, D: Deserializer<'de>, T: FromStr<Err: Display>>(
        deserializer: D,
    ) -> Result<T, D::Error> {
        let s = String::deserialize(deserializer)?;
        match T::from_str(&s) {
            Ok(val) => Ok(val),
            Err(e) => Err(D::Error::custom(e)),
        }
    }
}

mod serde_str_lower {
    use std::fmt::Display;
    use std::str::FromStr;

    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer, T: Display>(
        value: &T,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&value.to_string())
    }
    pub fn deserialize<'de, D: Deserializer<'de>, T: FromStr<Err: Display>>(
        deserializer: D,
    ) -> Result<T, D::Error> {
        let s = String::deserialize(deserializer)?;
        match T::from_str(&s.to_lowercase()) {
            Ok(val) => Ok(val),
            Err(e) => Err(D::Error::custom(e)),
        }
    }
}

mod serde_str_opt {
    use std::fmt::Display;
    use std::str::FromStr;

    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer, T: Display>(
        value: &Option<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if let Some(value) = value {
            serializer.collect_str(&value.to_string())
        } else {
            serializer.serialize_none()
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>, T: FromStr<Err: Display>>(
        deserializer: D,
    ) -> Result<Option<T>, D::Error> {
        let s = Option::<String>::deserialize(deserializer)?;
        let Some(s) = s else {
            return Ok(None);
        };

        match T::from_str(&s) {
            Ok(val) => Ok(Some(val)),
            Err(e) => Err(D::Error::custom(e)),
        }
    }
}

#[derive(Clone, Copy, Deserialize, Debug)]
pub enum SwAccess {
    Ro,
    Rw,
    Wo,
    Rw0c,
    Rw0s,
    Rw1c,
    Rw1s,
    R0w1c,
    Rc,
}
impl Display for SwAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match *self {
            SwAccess::Ro => "ro",
            SwAccess::Rw => "rw",
            SwAccess::Wo => "ro",
            SwAccess::Rw0c => "rw0c",
            SwAccess::Rw0s => "rw0s",
            SwAccess::Rw1c => "rw1c",
            SwAccess::Rw1s => "rw1s",
            SwAccess::R0w1c => "r0w1c",
            SwAccess::Rc => "rc",
        })
    }
}
impl FromStr for SwAccess {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "ro" => Ok(Self::Ro),
            "rw" => Ok(Self::Rw),
            "wo" => Ok(Self::Wo),
            "rw0c" => Ok(Self::Rw0c),
            "rw0s" => Ok(Self::Rw0s),
            "rw1c" => Ok(Self::Rw1c),
            "rw1s" => Ok(Self::Rw1s),
            "r0w1c" => Ok(Self::R0w1c),
            "rc" => Ok(Self::Rc),
            other => Err(format!("Unknown SwAccess {other:?}")),
        }
    }
}

#[derive(Deserialize, Debug)]
#[serde(untagged)]
pub enum Registers {
    SingleBank(Vec<RegisterCmd>),
    MultiBank(BTreeMap<String, Vec<RegisterCmd>>),
    Other(serde_json::Value),
}
impl Registers {
    pub fn banks(&self) -> Box<dyn Iterator<Item = (&str, &[RegisterCmd])> + '_> {
        match self {
            Self::SingleBank(v) => Box::new(iter::once(("regs", v.as_slice()))),
            Self::MultiBank(registers) => {
                Box::new(registers.iter().map(|(s, v)| (s.as_str(), v.as_slice())))
            }
            Self::Other(v) => panic!("{v:#?}"),
        }
    }
    pub fn num_banks(&self) -> usize {
        match self {
            Self::SingleBank(_) => 1,
            Self::MultiBank(registers) => registers.len(),
            Self::Other(v) => panic!("{v:#?}"),
        }
    }
}

#[derive(Deserialize, Debug)]
pub struct Ip {
    pub name: String,
    pub regwidth: u32,

    pub registers: Registers,
}

#[derive(Deserialize, Debug)]
pub struct Window {
    pub name: String,
    pub desc: String,
    pub items: u64,
    #[serde(with = "serde_str")]
    pub swaccess: SwAccess,
    #[serde(rename = "byte-write")]
    pub byte_write: bool,
    pub validbits: u8,
    pub unusual: bool,
}

#[derive(Deserialize, Debug)]
#[serde(untagged)]
pub enum RegisterCmd {
    MultiReg { multireg: MultiReg },
    Reserved { reserved: u64 },
    Single(Register),
    Window { window: Window },
    Other(serde_json::Value),
}

#[derive(Deserialize, Debug)]
pub struct MultiReg {
    #[serde(with = "serde_str")]
    pub count: u64,
    #[serde(flatten)]
    pub register: Register,
    #[serde(with = "serde_str_lower")]
    pub compact: bool,
}

#[derive(Deserialize, Debug)]
pub struct Register {
    pub name: String,
    pub desc: String,
    pub fields: Vec<RegisterField>,
    #[serde(with = "serde_str_lower")]
    pub hwext: bool,
    #[serde(with = "serde_str_lower")]
    pub hwqe: bool,
    #[serde(with = "serde_str_lower")]
    pub hwre: bool,
    #[serde(with = "serde_str_lower")]
    pub shadowed: bool,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
pub enum ResVal {
    Bool(#[serde(with = "serde_str_lower")] bool),
    Int(#[serde(with = "serde_str")] u64),
    Other(String),
}
impl ResVal {
    pub fn as_num(&self) -> u64 {
        match self {
            ResVal::Bool(val) => u64::from(*val),
            ResVal::Int(val) => *val,
            ResVal::Other(_) => 0,
        }
    }
}

#[derive(Deserialize, Debug)]
pub struct RegisterField {
    pub bits: String,
    #[serde(default)]
    pub desc: String,
    pub name: String,
    #[serde(with = "serde_str")]
    pub swaccess: SwAccess,
    #[serde(default, rename = "enum")]
    pub enums: Vec<EnumValue>,
    pub resval: ResVal,
}

#[derive(Deserialize, Debug)]
pub struct EnumValue {
    #[serde(with = "serde_str")]
    pub value: u32,
    #[serde(default)]
    pub name: String,
    pub desc: String,
}
