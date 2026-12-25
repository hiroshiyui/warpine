// SPDX-License-Identifier: GPL-3.0-or-later

//! How a message's fields are written and read back: little-endian, one
//! after the other, a list as its count and its items. Reading is strict and
//! bounded: a value that does not fit in what is left, that its type does
//! not have, or a list longer than [`MAX_ITEMS`] is no message. [`message!`]
//! writes both ways for a structure or an enumeration from its declaration,
//! so that they cannot differ.

/// The most items of a list, whatever its count says.
pub const MAX_ITEMS: usize = 65_536;

/// What is no message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed;

pub trait Wire: Sized {
    fn put(&self, out: &mut Vec<u8>);
    fn get(from: &mut &[u8]) -> Result<Self, Malformed>;
}

fn take<'a>(from: &mut &'a [u8], n: usize) -> Result<&'a [u8], Malformed> {
    let (head, rest) = from.split_at_checked(n).ok_or(Malformed)?;
    *from = rest;
    Ok(head)
}

macro_rules! number {
    ($($t:ty),*) => {$(
        impl Wire for $t {
            fn put(&self, out: &mut Vec<u8>) { out.extend_from_slice(&self.to_le_bytes()); }
            fn get(from: &mut &[u8]) -> Result<Self, Malformed> {
                Ok(<$t>::from_le_bytes(take(from, size_of::<$t>())?.try_into().map_err(|_| Malformed)?))
            }
        }
    )*};
}
number!(u8, u32, i32, u64);

impl Wire for bool {
    fn put(&self, out: &mut Vec<u8>) { out.push(u8::from(*self)); }
    fn get(from: &mut &[u8]) -> Result<Self, Malformed> {
        match u8::get(from)? { 0 => Ok(false), 1 => Ok(true), _ => Err(Malformed) }
    }
}

impl<T: Wire> Wire for Option<T> {
    fn put(&self, out: &mut Vec<u8>) {
        self.is_some().put(out);
        if let Some(v) = self { v.put(out); }
    }
    fn get(from: &mut &[u8]) -> Result<Self, Malformed> {
        Ok(if bool::get(from)? { Some(T::get(from)?) } else { None })
    }
}

impl<T: Wire> Wire for Vec<T> {
    /// A list past [`MAX_ITEMS`] is one its reader refuses.
    fn put(&self, out: &mut Vec<u8>) {
        u32::try_from(self.len()).unwrap_or(u32::MAX).put(out);
        for v in self { v.put(out); }
    }
    fn get(from: &mut &[u8]) -> Result<Self, Malformed> {
        let n = u32::get(from)? as usize;
        // Every item takes a byte at least: no count makes room for more
        // than came.
        if n > MAX_ITEMS || n > from.len() { return Err(Malformed); }
        (0..n).map(|_| T::get(from)).collect()
    }
}

impl Wire for String {
    fn put(&self, out: &mut Vec<u8>) {
        u32::try_from(self.len()).unwrap_or(u32::MAX).put(out);
        out.extend_from_slice(self.as_bytes());
    }
    fn get(from: &mut &[u8]) -> Result<Self, Malformed> {
        let n = u32::get(from)? as usize;
        if n > MAX_ITEMS { return Err(Malformed); }
        String::from_utf8(take(from, n)?.to_vec()).map_err(|_| Malformed)
    }
}

impl<A: Wire, B: Wire> Wire for (A, B) {
    fn put(&self, out: &mut Vec<u8>) { self.0.put(out); self.1.put(out); }
    fn get(from: &mut &[u8]) -> Result<Self, Malformed> { Ok((A::get(from)?, B::get(from)?)) }
}

/// The whole of `v` as bytes, and back: nothing may be left over.
pub fn encode<T: Wire>(v: &T) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    v.put(&mut out);
    out
}

pub fn decode<T: Wire>(mut bytes: &[u8]) -> Result<T, Malformed> {
    let v = T::get(&mut bytes)?;
    if bytes.is_empty() { Ok(v) } else { Err(Malformed) }
}

/// Declares a structure, or an enumeration whose variants have a number,
/// with [`Wire`] for it.
macro_rules! message {
    ($(#[$m:meta])* struct $name:ident { $($(#[$fm:meta])* $f:ident: $t:ty),* $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq, Default)]
        pub struct $name { $($(#[$fm])* pub $f: $t),* }
        impl $crate::gpu::wire::Wire for $name {
            fn put(&self, out: &mut Vec<u8>) { $($crate::gpu::wire::Wire::put(&self.$f, out);)* }
            fn get(from: &mut &[u8]) -> Result<Self, $crate::gpu::wire::Malformed> {
                Ok($name { $($f: $crate::gpu::wire::Wire::get(from)?),* })
            }
        }
    };
    ($(#[$m:meta])* enum $name:ident { $($(#[$vm:meta])* $n:literal = $v:ident $(($t:ty))? $({ $($f:ident: $ft:ty),* })?),* $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum $name { $($(#[$vm])* $v $(($t))? $({ $($f: $ft),* })?),* }
        impl $crate::gpu::wire::Wire for $name {
            fn put(&self, out: &mut Vec<u8>) {
                match self {
                    $(message!(@pattern $name $v $(($t) inner)? $({ $($f),* })?) => {
                        out.push($n);
                        $(<$t as $crate::gpu::wire::Wire>::put(inner, out);)?
                        $($($crate::gpu::wire::Wire::put($f, out);)*)?
                    })*
                }
            }
            fn get(from: &mut &[u8]) -> Result<Self, $crate::gpu::wire::Malformed> {
                match <u8 as $crate::gpu::wire::Wire>::get(from)? {
                    $($n => Ok($name::$v $((<$t as $crate::gpu::wire::Wire>::get(from)?))? $({ $($f: $crate::gpu::wire::Wire::get(from)?),* })?),)*
                    _ => Err($crate::gpu::wire::Malformed),
                }
            }
        }
    };
    (@pattern $name:ident $v:ident) => { $name::$v };
    (@pattern $name:ident $v:ident ($t:ty) $inner:ident) => { $name::$v($inner) };
    (@pattern $name:ident $v:ident { $($f:ident),* }) => { $name::$v { $($f),* } };
}
pub(super) use message;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_come_back_and_damaged_ones_do_not() {
        let v: (Vec<Option<u32>>, String) = (vec![Some(7), None], "ä".into());
        let bytes = encode(&v);
        assert_eq!(decode(&bytes), Ok(v.clone()));
        for n in 0..bytes.len() { assert_eq!(decode::<(Vec<Option<u32>>, String)>(&bytes[..n]), Err(Malformed), "cut at {n}"); }
        assert_eq!(decode::<(Vec<Option<u32>>, String)>(&[&bytes[..], &[0]].concat()), Err(Malformed), "something left over");
        assert_eq!(decode::<bool>(&[2]), Err(Malformed));
        assert_eq!(decode::<String>(&[1, 0, 0, 0, 0xFF]), Err(Malformed), "no text");
    }

    #[test]
    fn a_count_makes_no_room() {
        assert_eq!(decode::<Vec<u64>>(&u32::MAX.to_le_bytes()), Err(Malformed));
        assert_eq!(decode::<Vec<u64>>(&[5, 0, 0, 0, 1, 2, 3, 4, 5]), Err(Malformed));
        assert_eq!(decode::<Vec<u8>>(&[&(MAX_ITEMS as u32 + 1).to_le_bytes()[..], &vec![0; MAX_ITEMS + 1]].concat()), Err(Malformed));
    }
}
